//! Wallet rules: validation, ownership, and the shape clients see.

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use payments_shared::{
    money::{Currency, Money as FxMoney, Provider, Rounding, convert, cost, fee},
    platform::errors::{AppError, ErrorCode, Validation},
};

use crate::{
    dao::CreateQuoteParams,
    domain::{
        fx::Fx,
        model::{
            Account, AccountBalance, AccountKind, ConversionPage, Direction, EntryPage, FxQuote,
            Hold, Money, PostedTransaction, Reconciliation, StatementLine, Transfer,
            TrialBalanceRow,
        },
        store::{self, FX_ACCOUNT, Store},
    },
};

pub const SETTLEMENT_ACCOUNT: &str = store::SETTLEMENT_ACCOUNT;
pub const HOLDS_ACCOUNT: &str = store::HOLDS_ACCOUNT;
pub const MAX_AMOUNT: i64 = 100_000_000;
pub const DEFAULT_PAGE_SIZE: i64 = 20;
pub const MAX_PAGE_SIZE: i64 = 100;

#[derive(Clone)]
pub struct Service {
    store: Arc<Store>,
    user: Option<Uuid>,
    fx: Option<Arc<Fx>>,
}

impl Service {
    pub fn new(store: Store) -> Self {
        Self {
            store: Arc::new(store),
            user: None,
            fx: None,
        }
    }

    /// A service that only sees this user's wallets.
    pub fn as_user(&self, user: Uuid) -> Self {
        Self {
            store: self.store.clone(),
            user: Some(user),
            fx: self.fx.clone(),
        }
    }

    /// A service without a user: our own code, which sees everything.
    pub fn without_user(&self) -> Self {
        Self {
            store: self.store.clone(),
            user: None,
            fx: self.fx.clone(),
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Adds currency conversion to this service.
    pub fn with_fx(mut self, rates: Arc<dyn Provider>, quote_ttl: Duration, fee_bps: i64) -> Self {
        self.fx = Some(Arc::new(Fx {
            rates,
            quote_ttl,
            fee_bps,
        }));
        self
    }

    pub async fn create_wallet(&self, owner_id: &str, currency: &str) -> Result<Account, AppError> {
        let mut validation = Validation::new();
        let owner = Uuid::parse_str(owner_id)
            .ok()
            .filter(|owner| !owner.is_nil());
        if owner.is_none() {
            validation.add("owner_id", "must be a UUID");
        }
        if !valid_currency(currency) {
            validation.add("currency", "must be a three-letter ISO 4217 code, like USD");
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }

        if let Err(error) = self
            .store
            .system_account(SETTLEMENT_ACCOUNT, currency)
            .await
        {
            if error.error_code() == ErrorCode::NotFound {
                validation.add("currency", "unsupported currency");
                return Err(validation.finish().expect("a recorded field"));
            }
            return Err(error);
        }

        match self
            .store
            .create_account(crate::dao::CreateAccountParams {
                kind: AccountKind::Wallet,
                owner_id: owner,
                name: format!("{currency} wallet"),
                currency: currency.to_owned(),
                normal_balance: Direction::Credit,
            })
            .await
        {
            Ok(account) => Ok(account),
            Err(error) if error.error_code() == ErrorCode::Conflict => {
                Err(AppError::conflict()
                    .detail(format!("owner already has a wallet in {currency}")))
            }
            Err(error) => Err(error),
        }
    }

    pub async fn wallet(&self, id: Uuid) -> Result<Account, AppError> {
        let account = match self.store.account(id).await {
            Ok(account) => account,
            Err(error) if error.error_code() == ErrorCode::NotFound => {
                return Err(store::wallet_not_found());
            }
            Err(error) => return Err(error),
        };
        if !self.sees(&account) {
            return Err(store::wallet_not_found());
        }
        Ok(account)
    }

    pub async fn balance(&self, id: Uuid) -> Result<AccountBalance, AppError> {
        self.wallet(id).await?;
        self.store.balance(id).await
    }

    pub async fn deposit(
        &self,
        wallet_id: Uuid,
        amount: Money,
    ) -> Result<PostedTransaction, AppError> {
        let (settlement, wallet) = self.prepare_deposit(wallet_id, &amount).await?;
        self.store.deposit(settlement, wallet, amount.amount).await
    }

    pub async fn deposit_in(
        &self,
        connection: &mut sqlx::PgConnection,
        wallet_id: Uuid,
        amount: Money,
    ) -> Result<PostedTransaction, AppError> {
        let (settlement, wallet) = self.prepare_deposit(wallet_id, &amount).await?;
        self.store
            .deposit_in(connection, settlement, wallet, amount.amount)
            .await
    }

    async fn prepare_deposit(
        &self,
        wallet_id: Uuid,
        amount: &Money,
    ) -> Result<(Account, Account), AppError> {
        let mut validation = Validation::new();
        check_amount(&mut validation, amount.amount);
        let wallet = self.wallet(wallet_id).await?;
        if amount.currency != wallet.currency {
            validation.add(
                "currency",
                format!("must match the wallet's currency, {}", wallet.currency),
            );
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }
        if wallet.frozen {
            return Err(store::wallet_frozen().context(format!("wallet {}", wallet.id)));
        }

        let settlement = self
            .store
            .system_account(SETTLEMENT_ACCOUNT, &wallet.currency)
            .await
            .map_err(|error| {
                AppError::internal(std::io::Error::other(format!(
                    "settlement account for {}: {error}",
                    wallet.currency
                )))
            })?;
        Ok((settlement, wallet))
    }

    pub async fn transfer(
        &self,
        from_id: &str,
        to_id: &str,
        amount: Money,
    ) -> Result<Transfer, AppError> {
        let (from, to) = self.prepare_transfer(from_id, to_id, &amount).await?;
        let posted = self.store.transfer(from, to, amount.amount).await?;
        Ok(self.transfer_from(posted, amount))
    }

    pub async fn transfer_in(
        &self,
        connection: &mut sqlx::PgConnection,
        from_id: &str,
        to_id: &str,
        amount: Money,
    ) -> Result<Transfer, AppError> {
        let (from, to) = self.prepare_transfer(from_id, to_id, &amount).await?;
        let posted = self
            .store
            .transfer_in(connection, from, to, amount.amount)
            .await?;
        Ok(self.transfer_from(posted, amount))
    }

    async fn prepare_transfer(
        &self,
        from_id: &str,
        to_id: &str,
        amount: &Money,
    ) -> Result<(Account, Account), AppError> {
        let mut validation = Validation::new();
        check_amount(&mut validation, amount.amount);
        let from = self.wallet_field(&mut validation, "from", from_id).await?;
        let anonymous = self.without_user();
        let to = anonymous.wallet_field(&mut validation, "to", to_id).await?;

        if let (Some(from), Some(to)) = (&from, &to) {
            if from.id == to.id {
                validation.add("to", "must be a different wallet");
            } else if to.currency != from.currency {
                validation.add(
                    "to",
                    format!("must be a {} wallet, like from", from.currency),
                );
            } else if amount.currency != from.currency {
                validation.add(
                    "currency",
                    format!("must match the wallets' currency, {}", from.currency),
                );
            }
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }
        let (Some(from), Some(to)) = (from, to) else {
            unreachable!("validation would have refused a missing wallet");
        };

        if from.frozen {
            return Err(store::wallet_frozen().context(format!("wallet {}", from.id)));
        }
        if to.frozen {
            return Err(store::wallet_frozen().context(format!("wallet {}", to.id)));
        }
        Ok((from, to))
    }

    fn transfer_from(&self, posted: PostedTransaction, amount: Money) -> Transfer {
        Transfer {
            transaction_id: posted.transaction.id,
            from: posted.entries[0].account_id,
            to: posted.entries[1].account_id,
            amount,
            created_at: posted.transaction.created_at,
        }
    }

    pub async fn entries(
        &self,
        wallet_id: Uuid,
        cursor: &str,
        limit: i64,
    ) -> Result<EntryPage, AppError> {
        let mut validation = Validation::new();
        if !(1..=MAX_PAGE_SIZE).contains(&limit) {
            validation.add("limit", format!("must be between 1 and {MAX_PAGE_SIZE}"));
        }
        let before = match decode_cursor(cursor) {
            Ok(before) => before,
            Err(()) => {
                validation.add("cursor", "invalid cursor");
                0
            }
        };
        if let Some(error) = validation.finish() {
            return Err(error);
        }
        self.wallet(wallet_id).await?;

        let mut entries = self.store.entries(wallet_id, before, limit + 1).await?;
        let next_cursor = if entries.len() as i64 > limit {
            entries.truncate(limit as usize);
            entries
                .last()
                .map(|entry| encode_cursor(entry.id))
                .unwrap_or_default()
        } else {
            String::new()
        };
        Ok(EntryPage {
            entries,
            next_cursor,
        })
    }

    pub async fn hold(&self, id: Uuid, wallet_id: Uuid, amount: Money) -> Result<Hold, AppError> {
        let mut validation = Validation::new();
        check_amount(&mut validation, amount.amount);
        let wallet = self.wallet(wallet_id).await?;
        if amount.currency != wallet.currency {
            validation.add(
                "currency",
                format!("must match the wallet's currency, {}", wallet.currency),
            );
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }
        if wallet.frozen {
            return Err(store::wallet_frozen().context(format!("wallet {}", wallet.id)));
        }
        self.store.place_hold(id, wallet, amount.amount).await
    }

    pub async fn capture(&self, id: Uuid, to: Uuid) -> Result<Hold, AppError> {
        let destination = self.without_user().wallet(to).await?;
        self.store.settle_hold(id, Some(destination)).await
    }

    pub async fn release(&self, id: Uuid) -> Result<Hold, AppError> {
        self.store.settle_hold(id, None).await
    }

    pub async fn quote(&self, owner: Uuid, request: QuoteRequest) -> Result<FxQuote, AppError> {
        let fx = self
            .fx
            .as_ref()
            .ok_or_else(|| AppError::internal(std::io::Error::other("fx is not configured")))?;
        let mut validation = Validation::new();

        for (field, code) in [("from", &request.from), ("to", &request.to)] {
            match self.store.system_account(FX_ACCOUNT, code).await {
                Ok(_) => {}
                Err(error) if error.error_code() == ErrorCode::NotFound => {
                    validation.add(field, "unsupported currency");
                }
                Err(error) => return Err(error),
            }
        }
        if request.from == request.to {
            validation.add("to", "must be a different currency");
        }
        if (request.sell_amount == 0) == (request.buy_amount == 0) {
            validation.add("sell_amount", "set either sell_amount or buy_amount");
        }
        for (field, amount) in [
            ("sell_amount", request.sell_amount),
            ("buy_amount", request.buy_amount),
        ] {
            if !(0..=MAX_AMOUNT).contains(&amount) {
                validation.add(field, format!("must be between 1 and {MAX_AMOUNT}"));
            }
        }
        let (from_currency, to_currency) = match (
            Currency::try_from(request.from.as_str()),
            Currency::try_from(request.to.as_str()),
        ) {
            (Ok(from), Ok(to)) => (from, to),
            _ => {
                if let Some(error) = validation.finish() {
                    return Err(error);
                }
                return Err(AppError::internal(std::io::Error::other(
                    "fx currency was not validated",
                )));
            }
        };
        if let Some(error) = validation.finish() {
            return Err(error);
        }

        let rate = fx
            .rates
            .rate(from_currency, to_currency)
            .await
            .map_err(|error| {
                AppError::internal(std::io::Error::other(format!(
                    "rate for {}/{to_currency}: {error}",
                    request.from
                )))
            })?;

        let (sell, buy) = if request.sell_amount > 0 {
            let bought = convert(
                FxMoney::new(request.sell_amount, from_currency),
                to_currency,
                rate,
                Rounding::Down,
            )
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
            (request.sell_amount, bought.minor())
        } else {
            let paid = cost(
                FxMoney::new(request.buy_amount, to_currency),
                from_currency,
                rate,
            )
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
            (paid.minor(), request.buy_amount)
        };
        if buy == 0 {
            validation.add("sell_amount", "too small to buy anything");
        }
        if sell > MAX_AMOUNT {
            validation.add("buy_amount", format!("would cost more than {MAX_AMOUNT}"));
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }

        let fee = fee(FxMoney::new(sell, from_currency), fx.fee_bps)
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?
            .minor();
        self.store
            .create_quote(CreateQuoteParams {
                id: Uuid::now_v7(),
                owner_id: owner,
                sell_currency: request.from,
                sell_amount: sell,
                buy_currency: request.to,
                buy_amount: buy,
                fee,
                rate: rate.scaled(),
                ttl_seconds: fx.quote_ttl.as_secs_f64(),
            })
            .await
    }

    pub async fn convert(&self, owner: Uuid, id: Uuid) -> Result<FxQuote, AppError> {
        self.store.convert(owner, id).await
    }

    pub async fn convert_in(
        &self,
        connection: &mut sqlx::PgConnection,
        owner: Uuid,
        id: Uuid,
    ) -> Result<FxQuote, AppError> {
        self.store.convert_in(connection, owner, id).await
    }

    /// A page of `owner`'s executed conversions, newest first.
    pub async fn conversions(
        &self,
        owner: Uuid,
        cursor: &str,
        limit: i64,
    ) -> Result<ConversionPage, AppError> {
        let mut validation = Validation::new();
        if !(1..=MAX_PAGE_SIZE).contains(&limit) {
            validation.add("limit", format!("must be between 1 and {MAX_PAGE_SIZE}"));
        }
        let after = match decode_conversion_cursor(cursor) {
            Ok(after) => after,
            Err(()) => {
                validation.add("cursor", "invalid cursor");
                None
            }
        };
        if let Some(error) = validation.finish() {
            return Err(error);
        }

        let mut conversions = self.store.conversions(owner, after, limit + 1).await?;
        let next_cursor = if conversions.len() as i64 > limit {
            conversions.truncate(limit as usize);
            conversions
                .last()
                .map(|row| encode_conversion_cursor(row.created_at, row.transaction_id))
                .unwrap_or_default()
        } else {
            String::new()
        };
        Ok(ConversionPage {
            conversions,
            next_cursor,
        })
    }

    pub async fn statement(
        &self,
        wallet_id: Uuid,
        first: DateTime<Utc>,
        last: DateTime<Utc>,
    ) -> Result<Vec<StatementLine>, AppError> {
        let wallet = self.wallet(wallet_id).await?;
        self.store
            .statement(&wallet, first, last + chrono::Duration::days(1))
            .await
    }

    pub async fn trial_balance(
        &self,
        before: DateTime<Utc>,
    ) -> Result<Vec<TrialBalanceRow>, AppError> {
        self.store.trial_balance(before).await
    }

    pub async fn reconcile(&self) -> Result<Reconciliation, AppError> {
        self.store.reconcile().await
    }

    fn sees(&self, account: &Account) -> bool {
        if account.kind != AccountKind::Wallet {
            return false;
        }
        self.user.is_none_or(|user| account.owner_id == Some(user))
    }

    async fn wallet_field(
        &self,
        validation: &mut Validation,
        field: &str,
        id: &str,
    ) -> Result<Option<Account>, AppError> {
        let Ok(id) = Uuid::parse_str(id) else {
            validation.add(field, "must be a wallet ID");
            return Ok(None);
        };
        match self.wallet(id).await {
            Ok(wallet) => Ok(Some(wallet)),
            Err(error) if error.error_code() == ErrorCode::NotFound => {
                validation.add(field, "no such wallet");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

/// A request to price a conversion: sell `from`, or buy `to`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteRequest {
    pub from: String,
    pub to: String,
    pub sell_amount: i64,
    pub buy_amount: i64,
}

fn valid_currency(currency: &str) -> bool {
    currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_uppercase())
}

fn check_amount(validation: &mut Validation, amount: i64) {
    if amount <= 0 {
        validation.add(
            "amount",
            "must be a positive number of minor units, like 1050 for 10.50",
        );
    } else if amount > MAX_AMOUNT {
        validation.add("amount", format!("must be at most {MAX_AMOUNT}"));
    }
}

fn encode_cursor(id: i64) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id.to_string())
}

fn decode_cursor(cursor: &str) -> Result<i64, ()> {
    use base64::Engine as _;
    if cursor.is_empty() {
        return Ok(0);
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| ())?;
    let text = String::from_utf8(bytes).map_err(|_| ())?;
    let id: i64 = text.parse().map_err(|_| ())?;
    if id <= 0 || encode_cursor(id) != cursor {
        return Err(());
    }
    Ok(id)
}

fn encode_conversion_cursor(created_at: DateTime<Utc>, transaction_id: Uuid) -> String {
    use base64::Engine as _;
    let raw = format!(
        "{}\t{transaction_id}",
        created_at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
    );
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

fn decode_conversion_cursor(cursor: &str) -> Result<Option<(DateTime<Utc>, Uuid)>, ()> {
    use base64::Engine as _;
    let cursor = cursor.trim();
    if cursor.is_empty() {
        return Ok(None);
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| ())?;
    let raw = String::from_utf8(bytes).map_err(|_| ())?;
    let (time, id) = raw.split_once('\t').ok_or(())?;
    let created_at = DateTime::parse_from_rfc3339(time)
        .map_err(|_| ())?
        .with_timezone(&Utc);
    let transaction_id = Uuid::parse_str(id).map_err(|_| ())?;
    Ok(Some((created_at, transaction_id)))
}
