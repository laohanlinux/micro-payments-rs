//! The wallet's database layer: one transaction per operation, with row locks.

use std::{pin::Pin, time::Duration};

use chrono::{DateTime, Utc};
use rand::Rng as _;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use payments_shared::{
    events::wallet as wallet_events,
    money::Rate,
    platform::{
        errors::{AppError, ErrorCode},
        postgres::{MAX_ATTEMPTS, Retryable as _},
    },
};

use crate::{
    dao::{
        self as dbw, BalanceBeforeParams, CreateAccountParams, CreateEntryParams, CreateHoldParams,
        CreateQuoteParams, GetSystemAccountParams, GetWalletByCurrencyParams,
        ListEntriesByAccountParams, LockQuoteParams, SettleHoldParams, StatementPageParams,
        UseQuoteParams,
    },
    domain::{
        events::{enqueue, event_wallet},
        model::{
            Account, AccountBalance, AccountKind, Conversion, Direction, Discrepancy, Entry,
            FxQuote, Hold, HoldStatus, NewTransaction, PostedTransaction, Posting, Reconciliation,
            StatementLine, TransactionDescription, TrialBalanceRow,
        },
    },
};

#[derive(Clone)]
pub struct Store {
    pool: PgPool,
    reports: PgPool,
}

impl Store {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool: pool.clone(),
            reports: pool,
        }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Long reads get a pool of their own: a bulkhead, so payments never
    /// wait behind a statement for a connection.
    pub fn reports_on(mut self, reports: PgPool) -> Self {
        self.reports = reports;
        self
    }

    pub async fn create_account(&self, params: CreateAccountParams) -> Result<Account, AppError> {
        let wallet = params.kind == AccountKind::Wallet;
        self.in_tx(|connection| {
            let params = params.clone();
            Box::pin(async move {
                let account = dbw::create_account(&mut *connection, params).await;
                let account = match account {
                    Ok(account) => account,
                    Err(error) if is_unique_violation(&error) => return Err(account_exists()),
                    Err(error) => {
                        return Err(AppError::internal(error).context("create account"));
                    }
                };
                if wallet {
                    enqueue(
                        connection,
                        wallet_events::WALLET_CREATED,
                        account.id,
                        &event_wallet(&account)?,
                    )
                    .await?;
                }
                Ok(account)
            })
        })
        .await
    }

    pub async fn account(&self, id: Uuid) -> Result<Account, AppError> {
        dbw::get_account(&self.pool, id)
            .await
            .map_err(|error| AppError::internal(error).context("get account"))?
            .ok_or_else(account_not_found)
    }

    pub async fn system_account(&self, name: &str, currency: &str) -> Result<Account, AppError> {
        dbw::get_system_account(
            &self.pool,
            GetSystemAccountParams {
                name: name.to_owned(),
                currency: currency.to_owned(),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("get system account"))?
        .ok_or_else(account_not_found)
    }

    pub async fn balance(&self, id: Uuid) -> Result<AccountBalance, AppError> {
        dbw::get_account_balance(&self.pool, id)
            .await
            .map_err(|error| AppError::internal(error).context("get balance"))?
            .ok_or_else(account_not_found)
    }

    pub async fn entries(&self, id: Uuid, before: i64, limit: i64) -> Result<Vec<Entry>, AppError> {
        let before = if before <= 0 { i64::MAX } else { before };
        dbw::list_entries_by_account(
            &self.pool,
            ListEntriesByAccountParams {
                account_id: id,
                before_id: before,
                page_size: limit as i32,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("list entries"))
    }

    pub async fn post_transaction(
        &self,
        transaction: NewTransaction,
    ) -> Result<PostedTransaction, AppError> {
        self.in_tx(|connection| {
            let transaction = transaction.clone();
            Box::pin(async move { insert_transaction(connection, &transaction).await })
        })
        .await
    }

    pub async fn deposit(
        &self,
        settlement: Account,
        wallet: Account,
        amount: i64,
    ) -> Result<PostedTransaction, AppError> {
        let store = self.clone();
        self.in_tx(move |connection| {
            let store = store.clone();
            let settlement = settlement.clone();
            let wallet = wallet.clone();
            Box::pin(async move {
                store
                    .deposit_in(connection, settlement, wallet, amount)
                    .await
            })
        })
        .await
    }

    pub async fn deposit_in(
        &self,
        connection: &mut PgConnection,
        settlement: Account,
        wallet: Account,
        amount: i64,
    ) -> Result<PostedTransaction, AppError> {
        let wallet_id = wallet.id;

        lock_account(connection, wallet_id).await?;
        let current = get_account(connection, wallet_id).await?;
        if current.frozen {
            return Err(wallet_frozen().context(format!("wallet {}", current.id)));
        }

        let posted = insert_transaction(
            connection,
            &NewTransaction {
                description: TransactionDescription::Deposit,
                postings: vec![
                    Posting {
                        account_id: settlement.id,
                        direction: Direction::Debit,
                        amount,
                        currency: current.currency.clone(),
                    },
                    Posting {
                        account_id: current.id,
                        direction: Direction::Credit,
                        amount,
                        currency: current.currency.clone(),
                    },
                ],
            },
        )
        .await?;

        enqueue(
            connection,
            wallet_events::DEPOSIT_COMPLETED,
            current.id,
            &wallet_events::Deposit {
                transaction_id: posted.transaction.id,
                wallet: event_wallet(&current)?,
                amount,
            },
        )
        .await?;
        Ok(posted)
    }

    pub async fn transfer(
        &self,
        from: Account,
        to: Account,
        amount: i64,
    ) -> Result<PostedTransaction, AppError> {
        let store = self.clone();
        self.in_tx(move |connection| {
            let store = store.clone();
            let from = from.clone();
            let to = to.clone();
            Box::pin(async move { store.transfer_in(connection, from, to, amount).await })
        })
        .await
    }

    pub async fn transfer_in(
        &self,
        connection: &mut PgConnection,
        from: Account,
        to: Account,
        amount: i64,
    ) -> Result<PostedTransaction, AppError> {
        let from_id = from.id;
        let to_id = to.id;

        lock_in_order(connection, from_id, to_id).await?;
        let from = get_account(connection, from_id).await?;
        let to = get_account(connection, to_id).await?;
        if from.frozen {
            return Err(wallet_frozen().context(format!("wallet {}", from.id)));
        }
        if to.frozen {
            return Err(wallet_frozen().context(format!("wallet {}", to.id)));
        }
        if from.currency != to.currency {
            return Err(currency_mismatch().context(format!("wallet {}", to.id)));
        }

        let balance = get_balance(connection, from.id).await?;
        if balance < amount {
            return Err(insufficient_funds().context(format!("wallet {}", from.id)));
        }

        let posted = insert_transaction(
            connection,
            &NewTransaction {
                description: TransactionDescription::Transfer,
                postings: vec![
                    Posting {
                        account_id: from.id,
                        direction: Direction::Debit,
                        amount,
                        currency: from.currency.clone(),
                    },
                    Posting {
                        account_id: to.id,
                        direction: Direction::Credit,
                        amount,
                        currency: from.currency.clone(),
                    },
                ],
            },
        )
        .await?;

        enqueue(
            connection,
            wallet_events::TRANSFER_COMPLETED,
            from.id,
            &wallet_events::Transfer {
                transaction_id: posted.transaction.id,
                from: event_wallet(&from)?,
                to: event_wallet(&to)?,
                amount,
            },
        )
        .await?;
        Ok(posted)
    }

    pub async fn place_hold(
        &self,
        id: Uuid,
        wallet_id: Uuid,
        amount: i64,
    ) -> Result<Hold, AppError> {
        let store = self.clone();
        self.in_tx(move |connection| {
            let store = store.clone();
            Box::pin(async move { store.place_hold_in(connection, id, wallet_id, amount).await })
        })
        .await
    }

    pub async fn place_hold_in(
        &self,
        connection: &mut PgConnection,
        id: Uuid,
        wallet_id: Uuid,
        amount: i64,
    ) -> Result<Hold, AppError> {
        lock_account(connection, wallet_id).await?;
        if let Some(hold) = get_hold(connection, id).await? {
            if hold.wallet_id != wallet_id || hold.amount != amount {
                return Err(hold_conflict().context(format!("hold {id}")));
            }
            return Ok(hold);
        }

        let wallet = get_account(connection, wallet_id).await?;
        if wallet.frozen {
            return Err(wallet_frozen().context(format!("wallet {}", wallet.id)));
        }

        let balance = get_balance(connection, wallet_id).await?;
        if balance < amount {
            return Err(insufficient_funds().context(format!("wallet {wallet_id}")));
        }
        let holds = system_account(connection, HOLDS_ACCOUNT, &wallet.currency).await?;

        let posted = insert_transaction(
            connection,
            &NewTransaction {
                description: TransactionDescription::Hold,
                postings: vec![
                    Posting {
                        account_id: wallet_id,
                        direction: Direction::Debit,
                        amount,
                        currency: wallet.currency.clone(),
                    },
                    Posting {
                        account_id: holds.id,
                        direction: Direction::Credit,
                        amount,
                        currency: wallet.currency.clone(),
                    },
                ],
            },
        )
        .await?;

        dbw::create_hold(
            &mut *connection,
            CreateHoldParams {
                id,
                wallet_id,
                amount,
                currency: wallet.currency.clone(),
                hold_tx_id: posted.transaction.id,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("create hold"))
    }

    pub async fn settle_hold(&self, id: Uuid, to: Option<Account>) -> Result<Hold, AppError> {
        let store = self.clone();
        self.in_tx(move |connection| {
            let store = store.clone();
            let to = to.clone();
            Box::pin(async move { store.settle_hold_in(connection, id, to).await })
        })
        .await
    }

    pub async fn settle_hold_in(
        &self,
        connection: &mut PgConnection,
        id: Uuid,
        to: Option<Account>,
    ) -> Result<Hold, AppError> {
        let hold = dbw::lock_hold(&mut *connection, id)
            .await
            .map_err(|error| AppError::internal(error).context("lock hold"))?
            .ok_or_else(hold_not_found)?;

        let status = if to.is_some() {
            HoldStatus::Captured
        } else {
            HoldStatus::Released
        };
        if hold.status == status && (to.is_none() || hold.settled_to == to.as_ref().map(|a| a.id)) {
            return Ok(hold);
        }
        if hold.status != HoldStatus::Held {
            return Err(hold_settled().context(format!("hold {id} is {}", hold.status.as_str())));
        }

        let source = get_account(connection, hold.wallet_id).await?;
        let destination = match &to {
            Some(to) => {
                if to.currency != hold.currency {
                    return Err(currency_mismatch().context(format!("wallet {}", to.id)));
                }
                if to.frozen {
                    return Err(wallet_frozen().context(format!("wallet {}", to.id)));
                }
                to.clone()
            }
            None => source.clone(),
        };
        let holds = system_account(connection, HOLDS_ACCOUNT, &hold.currency).await?;

        let posted = insert_transaction(
            connection,
            &NewTransaction {
                description: status.into(),
                postings: vec![
                    Posting {
                        account_id: holds.id,
                        direction: Direction::Debit,
                        amount: hold.amount,
                        currency: hold.currency.clone(),
                    },
                    Posting {
                        account_id: destination.id,
                        direction: Direction::Credit,
                        amount: hold.amount,
                        currency: hold.currency.clone(),
                    },
                ],
            },
        )
        .await?;

        let settled = dbw::settle_hold(
            &mut *connection,
            SettleHoldParams {
                id,
                status,
                settled_to: Some(destination.id),
                settle_tx_id: Some(posted.transaction.id),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("settle hold"))?
        .ok_or_else(hold_not_found)?;

        if status == HoldStatus::Captured {
            enqueue(
                connection,
                wallet_events::TRANSFER_COMPLETED,
                source.id,
                &wallet_events::Transfer {
                    transaction_id: posted.transaction.id,
                    from: event_wallet(&source)?,
                    to: event_wallet(&destination)?,
                    amount: settled.amount,
                },
            )
            .await?;
        }
        Ok(settled)
    }

    pub async fn create_quote(&self, params: CreateQuoteParams) -> Result<FxQuote, AppError> {
        let quote = dbw::create_quote(&self.pool, params)
            .await
            .map_err(|error| AppError::internal(error).context("create quote"))?;
        FxQuote::try_from(quote)
    }

    pub async fn convert(&self, owner: Uuid, id: Uuid) -> Result<FxQuote, AppError> {
        let store = self.clone();
        self.in_tx(move |connection| {
            let store = store.clone();
            Box::pin(async move { store.convert_in(connection, owner, id).await })
        })
        .await
    }

    /// A user's executed conversions, newest first, after a keyset position.
    pub async fn conversions(
        &self,
        owner: Uuid,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<Conversion>, AppError> {
        let rows = dbw::list_conversions(&self.pool, owner, after, limit)
            .await
            .map_err(|error| AppError::internal(error).context("list conversions"))?;
        rows.into_iter().map(Conversion::try_from).collect()
    }

    pub async fn convert_in(
        &self,
        connection: &mut PgConnection,
        owner: Uuid,
        id: Uuid,
    ) -> Result<FxQuote, AppError> {
        let row = dbw::lock_quote(
            &mut *connection,
            LockQuoteParams {
                id,
                owner_id: owner,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("lock quote"))?;
        let Some(row) = row else {
            return Err(quote_not_found());
        };
        let expired = row.expired;
        let quote = dbw::FxQuote::from(row);
        if quote.transaction_id.is_some() {
            return Err(quote_used().context(format!("quote {id}")));
        }
        if expired {
            return Err(quote_expired().context(format!("quote {id}")));
        }

        let from = own_wallet(connection, owner, &quote.sell_currency).await?;
        let to = own_wallet(connection, owner, &quote.buy_currency).await?;
        lock_in_order(connection, from.id, to.id).await?;

        let balance = get_balance(connection, from.id).await?;
        if balance < quote.sell_amount + quote.fee {
            return Err(insufficient_funds().context(format!("wallet {}", from.id)));
        }

        let fx_sell = system_account(connection, FX_ACCOUNT, &quote.sell_currency).await?;
        let fx_buy = system_account(connection, FX_ACCOUNT, &quote.buy_currency).await?;
        let fees = system_account(connection, FX_FEES_ACCOUNT, &quote.sell_currency).await?;

        let mut postings = vec![
            Posting {
                account_id: from.id,
                direction: Direction::Debit,
                amount: quote.sell_amount,
                currency: quote.sell_currency.clone(),
            },
            Posting {
                account_id: fx_sell.id,
                direction: Direction::Credit,
                amount: quote.sell_amount,
                currency: quote.sell_currency.clone(),
            },
            Posting {
                account_id: fx_buy.id,
                direction: Direction::Debit,
                amount: quote.buy_amount,
                currency: quote.buy_currency.clone(),
            },
            Posting {
                account_id: to.id,
                direction: Direction::Credit,
                amount: quote.buy_amount,
                currency: quote.buy_currency.clone(),
            },
        ];
        if quote.fee > 0 {
            postings.push(Posting {
                account_id: from.id,
                direction: Direction::Debit,
                amount: quote.fee,
                currency: quote.sell_currency.clone(),
            });
            postings.push(Posting {
                account_id: fees.id,
                direction: Direction::Credit,
                amount: quote.fee,
                currency: quote.sell_currency.clone(),
            });
        }

        let posted = insert_transaction(
            connection,
            &NewTransaction {
                description: TransactionDescription::FxConversion,
                postings,
            },
        )
        .await?;
        let used = dbw::use_quote(
            &mut *connection,
            UseQuoteParams {
                id,
                transaction_id: Some(posted.transaction.id),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("use quote"))?
        .ok_or_else(quote_not_found)?;

        let rate = Rate::try_from(quote.rate)
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
        enqueue(
            connection,
            wallet_events::CONVERSION_COMPLETED,
            from.id,
            &wallet_events::Conversion {
                transaction_id: posted.transaction.id,
                quote_id: id,
                from: event_wallet(&from)?,
                to: event_wallet(&to)?,
                sold: quote.sell_amount,
                fee: quote.fee,
                bought: quote.buy_amount,
                rate,
            },
        )
        .await?;
        FxQuote::try_from(used)
    }

    /// A wallet's entries in [since, until), oldest first, each with the balance after it.
    pub async fn statement(
        &self,
        account: &Account,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<StatementLine>, AppError> {
        let mut transaction = self
            .reports
            .begin()
            .await
            .map_err(|error| AppError::internal(error).context("begin statement"))?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(|error| AppError::internal(error).context("statement isolation"))?;

        let mut balance = dbw::balance_before(
            &mut *transaction,
            BalanceBeforeParams {
                account_id: account.id,
                before: since,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("balance before"))?;

        let mut lines = Vec::new();
        let mut after_at = since;
        let mut after_id = 0_i64;
        loop {
            let rows = dbw::statement_page(
                &mut *transaction,
                StatementPageParams {
                    account_id: account.id,
                    after_at,
                    after_id,
                    until,
                    page_size: 500,
                },
            )
            .await
            .map_err(|error| AppError::internal(error).context("statement page"))?;

            let count = rows.len();
            for row in rows {
                let signed = if row.direction == account.normal_balance {
                    row.amount
                } else {
                    -row.amount
                };
                balance += signed;
                after_at = row.created_at;
                after_id = row.id;
                lines.push(StatementLine {
                    posted_at: row.created_at,
                    transaction_id: row.transaction_id,
                    description: row.description,
                    amount: signed,
                    balance,
                    currency: account.currency.clone(),
                });
            }
            if count < 500 {
                break;
            }
        }
        Ok(lines)
    }

    pub async fn trial_balance(
        &self,
        before: DateTime<Utc>,
    ) -> Result<Vec<TrialBalanceRow>, AppError> {
        dbw::trial_balance(&self.reports, before)
            .await
            .map_err(|error| AppError::internal(error).context("trial balance"))
    }

    /// Runs every ledger invariant in one repeatable-read snapshot.
    pub async fn reconcile(&self) -> Result<Reconciliation, AppError> {
        let mut transaction = self
            .reports
            .begin()
            .await
            .map_err(|error| AppError::internal(error).context("begin reconcile"))?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *transaction)
            .await
            .map_err(|error| AppError::internal(error).context("reconcile isolation"))?;

        let mut discrepancies = Vec::new();
        for (check, sql) in CHECKS {
            let rows: Vec<(String, String, i64, i64)> = sqlx::query_as(sql)
                .fetch_all(&mut *transaction)
                .await
                .map_err(|error| {
                    AppError::internal(error).context(format!("reconcile: {check}"))
                })?;
            for (reference, currency, expected, actual) in rows {
                discrepancies.push(Discrepancy {
                    check,
                    reference,
                    currency,
                    expected,
                    actual,
                });
            }
        }
        Ok(Reconciliation {
            checks: CHECKS.len(),
            discrepancies,
        })
    }

    async fn in_tx<T, F>(&self, mut work: F) -> Result<T, AppError>
    where
        T: Send,
        F: for<'a> FnMut(&'a mut PgConnection) -> WorkFuture<'a, T>,
    {
        let mut backoff = Duration::from_millis(10);
        for attempt in 1..=MAX_ATTEMPTS {
            match self.try_tx(&mut work).await {
                Ok(value) => return Ok(value),
                Err(error) if error.retryable() && attempt < MAX_ATTEMPTS => {
                    let ceiling = backoff.as_millis().max(1) as u64;
                    let wait = rand::rng().random_range(0..ceiling);
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    backoff = backoff.saturating_mul(2);
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("the final attempt returns")
    }

    async fn try_tx<T, F>(&self, work: &mut F) -> Result<T, AppError>
    where
        T: Send,
        F: for<'a> FnMut(&'a mut PgConnection) -> WorkFuture<'a, T>,
    {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| AppError::internal(error).context("begin"))?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *transaction)
            .await
            .map_err(|error| AppError::internal(error).context("read committed"))?;
        let value = work(&mut transaction).await?;
        transaction
            .commit()
            .await
            .map_err(|error| AppError::internal(error).context("commit"))?;
        Ok(value)
    }
}

type WorkFuture<'a, T> =
    Pin<Box<dyn std::future::Future<Output = Result<T, AppError>> + Send + 'a>>;

pub const FX_ACCOUNT: &str = "fx";
pub const FX_FEES_ACCOUNT: &str = "fx_fees";
pub const SETTLEMENT_ACCOUNT: &str = "settlement";
pub const HOLDS_ACCOUNT: &str = "holds";

const CHECKS: [(&str, &str); 5] = [
    (
        "trial_balance",
        "SELECT 'all entries'::text, currency, 0::bigint,
                sum(CASE direction WHEN 'debit' THEN amount ELSE -amount END)::bigint
         FROM entries GROUP BY currency
         HAVING sum(CASE direction WHEN 'debit' THEN amount ELSE -amount END) <> 0",
    ),
    (
        "unbalanced_transaction",
        "SELECT transaction_id::text, currency, 0::bigint,
                sum(CASE direction WHEN 'debit' THEN amount ELSE -amount END)::bigint
         FROM entries GROUP BY transaction_id, currency
         HAVING sum(CASE direction WHEN 'debit' THEN amount ELSE -amount END) <> 0",
    ),
    (
        "overdrawn_wallet",
        "SELECT b.account_id::text, b.currency, 0::bigint, b.balance
         FROM account_balances b JOIN accounts a ON a.id = b.account_id
         WHERE a.kind = 'wallet' AND b.balance < 0",
    ),
    (
        "holds_account",
        "SELECT b.account_id::text, b.currency, coalesce(h.held, 0)::bigint, b.balance
         FROM account_balances b JOIN accounts a ON a.id = b.account_id
         LEFT JOIN (SELECT currency, sum(amount) AS held FROM holds WHERE status = 'held'
             GROUP BY currency) h ON h.currency = b.currency
         WHERE a.kind = 'system' AND a.name = 'holds' AND b.balance <> coalesce(h.held, 0)",
    ),
    (
        "outbox_lag",
        "SELECT 'outbox'::text, ''::text, 300::bigint,
                extract(epoch FROM now() - min(created_at))::bigint
         FROM outbox WHERE published_at IS NULL
         HAVING min(created_at) < now() - interval '5 minutes'",
    ),
];

async fn own_wallet(
    connection: &mut PgConnection,
    owner: Uuid,
    currency: &str,
) -> Result<Account, AppError> {
    let account = dbw::get_wallet_by_currency(
        &mut *connection,
        GetWalletByCurrencyParams {
            owner_id: Some(owner),
            currency: currency.to_owned(),
        },
    )
    .await
    .map_err(|error| AppError::internal(error).context("get wallet"))?;
    match account {
        Some(account) if account.frozen => {
            Err(wallet_frozen().context(format!("wallet {}", account.id)))
        }
        Some(account) => Ok(account),
        None => Err(wallet_required().context(format!("no {currency} wallet"))),
    }
}

async fn insert_transaction(
    connection: &mut PgConnection,
    new: &NewTransaction,
) -> Result<PostedTransaction, AppError> {
    let transaction = dbw::create_transaction(&mut *connection, new.description.as_str())
        .await
        .map_err(|error| AppError::internal(error).context("insert transaction"))?;

    let mut entries = Vec::with_capacity(new.postings.len());
    for posting in &new.postings {
        let entry = dbw::create_entry(
            &mut *connection,
            CreateEntryParams {
                transaction_id: transaction.id,
                account_id: posting.account_id,
                direction: posting.direction,
                amount: posting.amount,
                currency: posting.currency.clone(),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("insert entry"))?;
        entries.push(entry);
    }

    Ok(PostedTransaction {
        transaction,
        entries,
    })
}

async fn get_account(connection: &mut PgConnection, id: Uuid) -> Result<Account, AppError> {
    dbw::get_account(&mut *connection, id)
        .await
        .map_err(|error| AppError::internal(error).context("get account"))?
        .ok_or_else(account_not_found)
}

async fn get_balance(connection: &mut PgConnection, id: Uuid) -> Result<i64, AppError> {
    dbw::get_account_balance(&mut *connection, id)
        .await
        .map_err(|error| AppError::internal(error).context("get balance"))?
        .map(|balance| balance.balance)
        .ok_or_else(account_not_found)
}

async fn system_account(
    connection: &mut PgConnection,
    name: &str,
    currency: &str,
) -> Result<Account, AppError> {
    dbw::get_system_account(
        &mut *connection,
        GetSystemAccountParams {
            name: name.to_owned(),
            currency: currency.to_owned(),
        },
    )
    .await
    .map_err(|error| AppError::internal(error).context("get system account"))?
    .ok_or_else(account_not_found)
}

async fn get_hold(connection: &mut PgConnection, id: Uuid) -> Result<Option<Hold>, AppError> {
    dbw::get_hold(&mut *connection, id)
        .await
        .map_err(|error| AppError::internal(error).context("get hold"))
}

async fn lock_account(connection: &mut PgConnection, id: Uuid) -> Result<(), AppError> {
    dbw::lock_account(&mut *connection, id)
        .await
        .map_err(|error| AppError::internal(error).context("lock account"))?
        .ok_or_else(account_not_found)?;
    Ok(())
}

async fn lock_in_order(connection: &mut PgConnection, a: Uuid, b: Uuid) -> Result<(), AppError> {
    let (first, second) = if a.as_bytes() <= b.as_bytes() {
        (a, b)
    } else {
        (b, a)
    };
    lock_account(connection, first).await?;
    lock_account(connection, second).await
}

fn is_unique_violation(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(database) if database.code().as_deref() == Some("23505"))
}

pub fn account_not_found() -> AppError {
    AppError::not_found_message("account not found")
}

pub fn account_exists() -> AppError {
    AppError::conflict().detail("account already exists")
}

pub fn wallet_not_found() -> AppError {
    AppError::not_found_message("wallet not found")
}

pub fn wallet_frozen() -> AppError {
    AppError::from(ErrorCode::WalletFrozen)
}

pub fn currency_mismatch() -> AppError {
    AppError::from(ErrorCode::CurrencyMismatch)
}

pub fn insufficient_funds() -> AppError {
    AppError::from(ErrorCode::InsufficientFunds)
}

pub fn hold_conflict() -> AppError {
    AppError::conflict().detail("has different terms")
}

pub fn hold_not_found() -> AppError {
    AppError::not_found_message("hold not found")
}

pub fn hold_settled() -> AppError {
    AppError::from(ErrorCode::HoldSettled)
}

pub fn quote_not_found() -> AppError {
    AppError::not_found_message("quote not found")
}

pub fn quote_expired() -> AppError {
    AppError::from(ErrorCode::QuoteExpired)
}

pub fn quote_used() -> AppError {
    AppError::from(ErrorCode::QuoteUsed)
}

pub fn wallet_required() -> AppError {
    AppError::from(ErrorCode::WalletRequired)
}
