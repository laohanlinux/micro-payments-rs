//! Accounts and their derived balances.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use super::ledger::EntryDirection;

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

const GET_WALLET_BY_CURRENCY: &str = r#"
SELECT * FROM accounts
WHERE kind = 'wallet' AND owner_id = $1 AND currency = $2
"#;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetWalletByCurrencyParams {
    pub owner_id: Option<Uuid>,
    pub currency: String,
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
