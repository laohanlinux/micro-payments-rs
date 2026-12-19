//! Double-entry transactions, entries, statements, and trial balances.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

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
