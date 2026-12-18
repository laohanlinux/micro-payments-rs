//! Double-entry ledger, wallets, holds, FX quotes, and reports.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

const CREATE_ACCOUNT: &str = r#"
INSERT INTO accounts (kind, owner_id, name, currency, normal_balance)
VALUES ($1, $2, $3, $4, $5)
RETURNING *
"#;

const GET_ACCOUNT: &str = r#"
SELECT * FROM accounts
WHERE id = $1
"#;

const GET_SYSTEM_ACCOUNT: &str = r#"
SELECT * FROM accounts
WHERE kind = 'system' AND name = $1 AND currency = $2
"#;

const LIST_ACCOUNTS_BY_OWNER: &str = r#"
SELECT * FROM accounts
WHERE owner_id = $1::uuid
ORDER BY created_at
"#;

const GET_ACCOUNT_BALANCE: &str = r#"
SELECT * FROM account_balances
WHERE account_id = $1
"#;

const LOCK_ACCOUNT: &str = r#"
SELECT id FROM accounts
WHERE id = $1
FOR UPDATE
"#;

const CREATE_QUOTE: &str = r#"
INSERT INTO fx_quotes (id, owner_id, sell_currency, sell_amount, buy_currency,
                       buy_amount, fee, rate, expires_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + make_interval(secs => $9))
RETURNING *
"#;

const LOCK_QUOTE: &str = r#"
SELECT *, expires_at <= now() AS expired FROM fx_quotes
WHERE id = $1 AND owner_id = $2
FOR UPDATE
"#;

const USE_QUOTE: &str = r#"
UPDATE fx_quotes SET transaction_id = $2
WHERE id = $1
RETURNING *
"#;

const GET_WALLET_BY_CURRENCY: &str = r#"
SELECT * FROM accounts
WHERE kind = 'wallet' AND owner_id = $1 AND currency = $2
"#;

const CREATE_HOLD: &str = r#"
INSERT INTO holds (id, wallet_id, amount, currency, hold_tx_id)
VALUES ($1, $2, $3, $4, $5)
RETURNING *
"#;

const GET_HOLD: &str = r#"
SELECT * FROM holds
WHERE id = $1
"#;

const LOCK_HOLD: &str = r#"
SELECT * FROM holds
WHERE id = $1
FOR UPDATE
"#;

const SETTLE_HOLD: &str = r#"
UPDATE holds
SET status = $2, settled_to = $3, settle_tx_id = $4, settled_at = now()
WHERE id = $1 AND status = 'held'
RETURNING *
"#;

const CREATE_TRANSACTION: &str = r#"
INSERT INTO transactions (description)
VALUES ($1)
RETURNING *
"#;

const CREATE_ENTRY: &str = r#"
INSERT INTO entries (transaction_id, account_id, direction, amount, currency)
VALUES ($1, $2, $3, $4, $5)
RETURNING *
"#;

const LIST_ENTRIES_BY_ACCOUNT: &str = r#"
SELECT * FROM entries
WHERE account_id = $1
  AND id < $2
ORDER BY id DESC
LIMIT $3
"#;

const BALANCE_BEFORE: &str = r#"
SELECT coalesce(sum(CASE WHEN e.direction = a.normal_balance THEN e.amount ELSE -e.amount END), 0)::bigint
FROM entries e
JOIN accounts a ON a.id = e.account_id
WHERE e.account_id = $1 AND e.created_at < $2
"#;

const STATEMENT_PAGE: &str = r#"
SELECT e.id, e.created_at, e.transaction_id, t.description, e.direction, e.amount
FROM entries e
JOIN transactions t ON t.id = e.transaction_id
WHERE e.account_id = $1
  AND (e.created_at, e.id) > ($2::timestamptz, $3::bigint)
  AND e.created_at < $4
ORDER BY e.created_at, e.id
LIMIT $5
"#;

const TRIAL_BALANCE: &str = r#"
SELECT currency, coalesce(account, 'total')::text AS account,
       sum(debit)::bigint AS debits, sum(credit)::bigint AS credits
FROM (
    SELECT a.currency, CASE a.kind WHEN 'wallet' THEN 'customer wallets' ELSE a.name END AS account,
           CASE e.direction WHEN 'debit' THEN e.amount ELSE 0 END AS debit,
           CASE e.direction WHEN 'credit' THEN e.amount ELSE 0 END AS credit
    FROM entries e
    JOIN accounts a ON a.id = e.account_id
    WHERE e.created_at < $1
) AS lines
GROUP BY currency, ROLLUP (account)
ORDER BY currency, account IS NULL, account
"#;

const INSERT_OUTBOX_EVENT: &str = r#"
INSERT INTO outbox (event_id, subject, payload, trace_context)
VALUES ($1, $2, $3::json, $4)
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "entry_direction", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum EntryDirection {
    Debit,
    Credit,
}

impl EntryDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debit => "debit",
            Self::Credit => "credit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "account_kind", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    Wallet,
    System,
}

impl AccountKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wallet => "wallet",
            Self::System => "system",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "hold_status", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum HoldStatus {
    Held,
    Captured,
    Released,
}

impl HoldStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Captured => "captured",
            Self::Released => "released",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct Account {
    pub id: Uuid,
    pub owner_id: Option<Uuid>,
    pub name: String,
    pub currency: String,
    pub normal_balance: EntryDirection,
    pub created_at: DateTime<Utc>,
    pub kind: AccountKind,
    pub frozen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct AccountBalance {
    pub account_id: Uuid,
    pub name: String,
    pub currency: String,
    pub balance: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct Transaction {
    pub id: Uuid,
    pub description: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct Entry {
    pub id: i64,
    pub transaction_id: Uuid,
    pub account_id: Uuid,
    pub direction: EntryDirection,
    pub amount: i64,
    pub currency: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct Hold {
    pub id: Uuid,
    pub wallet_id: Uuid,
    pub amount: i64,
    pub currency: String,
    pub status: HoldStatus,
    pub hold_tx_id: Uuid,
    pub settled_to: Option<Uuid>,
    pub settle_tx_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub settled_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct FxQuote {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub sell_currency: String,
    pub sell_amount: i64,
    pub buy_currency: String,
    pub buy_amount: i64,
    pub fee: i64,
    /// Exact rate in ten-billionths.
    pub rate: i64,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub transaction_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct LockQuoteRow {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub sell_currency: String,
    pub sell_amount: i64,
    pub buy_currency: String,
    pub buy_amount: i64,
    pub fee: i64,
    pub rate: i64,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub transaction_id: Option<Uuid>,
    pub expired: bool,
}

impl From<LockQuoteRow> for FxQuote {
    fn from(row: LockQuoteRow) -> Self {
        Self {
            id: row.id,
            owner_id: row.owner_id,
            sell_currency: row.sell_currency,
            sell_amount: row.sell_amount,
            buy_currency: row.buy_currency,
            buy_amount: row.buy_amount,
            fee: row.fee,
            rate: row.rate,
            expires_at: row.expires_at,
            created_at: row.created_at,
            transaction_id: row.transaction_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct StatementPageRow {
    pub id: i64,
    pub created_at: DateTime<Utc>,
    pub transaction_id: Uuid,
    pub description: String,
    pub direction: EntryDirection,
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct TrialBalanceRow {
    pub currency: String,
    pub account: String,
    pub debits: i64,
    pub credits: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct IdempotencyKey {
    pub scope: String,
    pub key: String,
    pub fingerprint: Vec<u8>,
    pub status: String,
    pub response_code: Option<i32>,
    pub response_body: Option<Vec<u8>>,
    pub created_at: DateTime<Utc>,
    pub locked_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow)]
pub struct JobRun {
    pub id: i64,
    pub job: String,
    pub slot: DateTime<Utc>,
    pub status: String,
    pub summary: Option<Value>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow)]
pub struct OutboxEvent {
    pub seq: i64,
    pub event_id: Uuid,
    pub subject: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    pub published_at: Option<DateTime<Utc>>,
    pub trace_context: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAccountParams {
    pub kind: AccountKind,
    pub owner_id: Option<Uuid>,
    pub name: String,
    pub currency: String,
    pub normal_balance: EntryDirection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetSystemAccountParams {
    pub name: String,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateQuoteParams {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub sell_currency: String,
    pub sell_amount: i64,
    pub buy_currency: String,
    pub buy_amount: i64,
    pub fee: i64,
    pub rate: i64,
    pub ttl_seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockQuoteParams {
    pub id: Uuid,
    pub owner_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseQuoteParams {
    pub id: Uuid,
    pub transaction_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetWalletByCurrencyParams {
    pub owner_id: Option<Uuid>,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateHoldParams {
    pub id: Uuid,
    pub wallet_id: Uuid,
    pub amount: i64,
    pub currency: String,
    pub hold_tx_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettleHoldParams {
    pub id: Uuid,
    pub status: HoldStatus,
    pub settled_to: Option<Uuid>,
    pub settle_tx_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateEntryParams {
    pub transaction_id: Uuid,
    pub account_id: Uuid,
    pub direction: EntryDirection,
    pub amount: i64,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntriesByAccountParams {
    pub account_id: Uuid,
    pub before_id: i64,
    pub page_size: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceBeforeParams {
    pub account_id: Uuid,
    pub before: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementPageParams {
    pub account_id: Uuid,
    pub after_at: DateTime<Utc>,
    pub after_id: i64,
    pub until: DateTime<Utc>,
    pub page_size: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertOutboxEventParams {
    pub event_id: Uuid,
    pub subject: String,
    /// Exact JSON text stored in the `json` column without key reordering.
    pub payload: String,
    pub trace_context: Value,
}

pub async fn create_account<'e, E>(
    executor: E,
    params: CreateAccountParams,
) -> sqlx::Result<Account>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Account>(CREATE_ACCOUNT)
        .bind(params.kind)
        .bind(params.owner_id)
        .bind(params.name)
        .bind(params.currency)
        .bind(params.normal_balance)
        .fetch_one(executor)
        .await
}

pub async fn get_account<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<Account>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Account>(GET_ACCOUNT)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn get_system_account<'e, E>(
    executor: E,
    params: GetSystemAccountParams,
) -> sqlx::Result<Option<Account>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Account>(GET_SYSTEM_ACCOUNT)
        .bind(params.name)
        .bind(params.currency)
        .fetch_optional(executor)
        .await
}

pub async fn list_accounts_by_owner<'e, E>(
    executor: E,
    owner_id: Uuid,
) -> sqlx::Result<Vec<Account>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Account>(LIST_ACCOUNTS_BY_OWNER)
        .bind(owner_id)
        .fetch_all(executor)
        .await
}

pub async fn get_account_balance<'e, E>(
    executor: E,
    account_id: Uuid,
) -> sqlx::Result<Option<AccountBalance>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, AccountBalance>(GET_ACCOUNT_BALANCE)
        .bind(account_id)
        .fetch_optional(executor)
        .await
}

pub async fn lock_account<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<Uuid>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_scalar::<_, Uuid>(LOCK_ACCOUNT)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn create_quote<'e, E>(executor: E, params: CreateQuoteParams) -> sqlx::Result<FxQuote>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, FxQuote>(CREATE_QUOTE)
        .bind(params.id)
        .bind(params.owner_id)
        .bind(params.sell_currency)
        .bind(params.sell_amount)
        .bind(params.buy_currency)
        .bind(params.buy_amount)
        .bind(params.fee)
        .bind(params.rate)
        .bind(params.ttl_seconds)
        .fetch_one(executor)
        .await
}

pub async fn lock_quote<'e, E>(
    executor: E,
    params: LockQuoteParams,
) -> sqlx::Result<Option<LockQuoteRow>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, LockQuoteRow>(LOCK_QUOTE)
        .bind(params.id)
        .bind(params.owner_id)
        .fetch_optional(executor)
        .await
}

pub async fn use_quote<'e, E>(executor: E, params: UseQuoteParams) -> sqlx::Result<Option<FxQuote>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, FxQuote>(USE_QUOTE)
        .bind(params.id)
        .bind(params.transaction_id)
        .fetch_optional(executor)
        .await
}

pub async fn get_wallet_by_currency<'e, E>(
    executor: E,
    params: GetWalletByCurrencyParams,
) -> sqlx::Result<Option<Account>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Account>(GET_WALLET_BY_CURRENCY)
        .bind(params.owner_id)
        .bind(params.currency)
        .fetch_optional(executor)
        .await
}

pub async fn create_hold<'e, E>(executor: E, params: CreateHoldParams) -> sqlx::Result<Hold>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Hold>(CREATE_HOLD)
        .bind(params.id)
        .bind(params.wallet_id)
        .bind(params.amount)
        .bind(params.currency)
        .bind(params.hold_tx_id)
        .fetch_one(executor)
        .await
}

pub async fn get_hold<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<Hold>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Hold>(GET_HOLD)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn lock_hold<'e, E>(executor: E, id: Uuid) -> sqlx::Result<Option<Hold>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Hold>(LOCK_HOLD)
        .bind(id)
        .fetch_optional(executor)
        .await
}

pub async fn settle_hold<'e, E>(executor: E, params: SettleHoldParams) -> sqlx::Result<Option<Hold>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Hold>(SETTLE_HOLD)
        .bind(params.id)
        .bind(params.status)
        .bind(params.settled_to)
        .bind(params.settle_tx_id)
        .fetch_optional(executor)
        .await
}

pub async fn create_transaction<'e, E>(executor: E, description: &str) -> sqlx::Result<Transaction>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Transaction>(CREATE_TRANSACTION)
        .bind(description)
        .fetch_one(executor)
        .await
}

pub async fn create_entry<'e, E>(executor: E, params: CreateEntryParams) -> sqlx::Result<Entry>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Entry>(CREATE_ENTRY)
        .bind(params.transaction_id)
        .bind(params.account_id)
        .bind(params.direction)
        .bind(params.amount)
        .bind(params.currency)
        .fetch_one(executor)
        .await
}

pub async fn list_entries_by_account<'e, E>(
    executor: E,
    params: ListEntriesByAccountParams,
) -> sqlx::Result<Vec<Entry>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, Entry>(LIST_ENTRIES_BY_ACCOUNT)
        .bind(params.account_id)
        .bind(params.before_id)
        .bind(params.page_size)
        .fetch_all(executor)
        .await
}

pub async fn balance_before<'e, E>(executor: E, params: BalanceBeforeParams) -> sqlx::Result<i64>
where
    E: PgExecutor<'e>,
{
    sqlx::query_scalar::<_, i64>(BALANCE_BEFORE)
        .bind(params.account_id)
        .bind(params.before)
        .fetch_one(executor)
        .await
}

pub async fn statement_page<'e, E>(
    executor: E,
    params: StatementPageParams,
) -> sqlx::Result<Vec<StatementPageRow>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, StatementPageRow>(STATEMENT_PAGE)
        .bind(params.account_id)
        .bind(params.after_at)
        .bind(params.after_id)
        .bind(params.until)
        .bind(params.page_size)
        .fetch_all(executor)
        .await
}

pub async fn trial_balance<'e, E>(
    executor: E,
    before: DateTime<Utc>,
) -> sqlx::Result<Vec<TrialBalanceRow>>
where
    E: PgExecutor<'e>,
{
    sqlx::query_as::<_, TrialBalanceRow>(TRIAL_BALANCE)
        .bind(before)
        .fetch_all(executor)
        .await
}

pub async fn insert_outbox_event<'e, E>(
    executor: E,
    params: InsertOutboxEventParams,
) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(INSERT_OUTBOX_EVENT)
        .bind(params.event_id)
        .bind(params.subject)
        .bind(params.payload)
        .bind(params.trace_context)
        .execute(executor)
        .await?;
    Ok(())
}

/// Pool-backed handle mirroring sqlc's `Queries` type.
#[derive(Clone, Debug)]
pub struct Queries {
    pool: PgPool,
}

impl Queries {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn create_account(&self, params: CreateAccountParams) -> sqlx::Result<Account> {
        create_account(&self.pool, params).await
    }

    pub async fn get_account(&self, id: Uuid) -> sqlx::Result<Option<Account>> {
        get_account(&self.pool, id).await
    }

    pub async fn get_system_account(
        &self,
        params: GetSystemAccountParams,
    ) -> sqlx::Result<Option<Account>> {
        get_system_account(&self.pool, params).await
    }

    pub async fn list_accounts_by_owner(&self, owner_id: Uuid) -> sqlx::Result<Vec<Account>> {
        list_accounts_by_owner(&self.pool, owner_id).await
    }

    pub async fn get_account_balance(
        &self,
        account_id: Uuid,
    ) -> sqlx::Result<Option<AccountBalance>> {
        get_account_balance(&self.pool, account_id).await
    }

    pub async fn lock_account(&self, id: Uuid) -> sqlx::Result<Option<Uuid>> {
        lock_account(&self.pool, id).await
    }

    pub async fn create_quote(&self, params: CreateQuoteParams) -> sqlx::Result<FxQuote> {
        create_quote(&self.pool, params).await
    }

    pub async fn lock_quote(&self, params: LockQuoteParams) -> sqlx::Result<Option<LockQuoteRow>> {
        lock_quote(&self.pool, params).await
    }

    pub async fn use_quote(&self, params: UseQuoteParams) -> sqlx::Result<Option<FxQuote>> {
        use_quote(&self.pool, params).await
    }

    pub async fn get_wallet_by_currency(
        &self,
        params: GetWalletByCurrencyParams,
    ) -> sqlx::Result<Option<Account>> {
        get_wallet_by_currency(&self.pool, params).await
    }

    pub async fn create_hold(&self, params: CreateHoldParams) -> sqlx::Result<Hold> {
        create_hold(&self.pool, params).await
    }

    pub async fn get_hold(&self, id: Uuid) -> sqlx::Result<Option<Hold>> {
        get_hold(&self.pool, id).await
    }

    pub async fn lock_hold(&self, id: Uuid) -> sqlx::Result<Option<Hold>> {
        lock_hold(&self.pool, id).await
    }

    pub async fn settle_hold(&self, params: SettleHoldParams) -> sqlx::Result<Option<Hold>> {
        settle_hold(&self.pool, params).await
    }

    pub async fn create_transaction(&self, description: &str) -> sqlx::Result<Transaction> {
        create_transaction(&self.pool, description).await
    }

    pub async fn create_entry(&self, params: CreateEntryParams) -> sqlx::Result<Entry> {
        create_entry(&self.pool, params).await
    }

    pub async fn list_entries_by_account(
        &self,
        params: ListEntriesByAccountParams,
    ) -> sqlx::Result<Vec<Entry>> {
        list_entries_by_account(&self.pool, params).await
    }

    pub async fn balance_before(&self, params: BalanceBeforeParams) -> sqlx::Result<i64> {
        balance_before(&self.pool, params).await
    }

    pub async fn statement_page(
        &self,
        params: StatementPageParams,
    ) -> sqlx::Result<Vec<StatementPageRow>> {
        statement_page(&self.pool, params).await
    }

    pub async fn trial_balance(&self, before: DateTime<Utc>) -> sqlx::Result<Vec<TrialBalanceRow>> {
        trial_balance(&self.pool, before).await
    }

    pub async fn insert_outbox_event(&self, params: InsertOutboxEventParams) -> sqlx::Result<()> {
        insert_outbox_event(&self.pool, params).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_enums_keep_their_wire_names() {
        assert_eq!(EntryDirection::Debit.as_str(), "debit");
        assert_eq!(EntryDirection::Credit.as_str(), "credit");
        assert_eq!(AccountKind::Wallet.as_str(), "wallet");
        assert_eq!(AccountKind::System.as_str(), "system");
        assert_eq!(HoldStatus::Held.as_str(), "held");
        assert_eq!(HoldStatus::Captured.as_str(), "captured");
        assert_eq!(HoldStatus::Released.as_str(), "released");
    }
}
