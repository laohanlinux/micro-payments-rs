//! Wallet API types, ledger postings, and report shapes.

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use payments_shared::{
    money::{Currency, Money as FxMoney, Rate, format as fx_format},
    platform::errors::AppError,
};

use crate::dao;

pub use crate::dao::EntryDirection as Direction;
pub use crate::dao::{
    Account, AccountBalance, AccountKind, Entry, Hold, HoldStatus, TrialBalanceRow,
};

/// An amount in minor units of a currency. Never a float.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Money {
    pub amount: i64,
    pub currency: String,
}

impl Money {
    pub fn fx(&self) -> Result<FxMoney, AppError> {
        let currency = Currency::try_from(self.currency.as_str())
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
        Ok(FxMoney::new(self.amount, currency))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct FxQuote {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub sell_currency: String,
    pub sell_amount: i64,
    pub buy_currency: String,
    pub buy_amount: i64,
    pub fee: i64,
    pub rate: Rate,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub transaction_id: Option<Uuid>,
}

impl TryFrom<dao::FxQuote> for FxQuote {
    type Error = AppError;

    fn try_from(quote: dao::FxQuote) -> Result<Self, Self::Error> {
        let rate = Rate::try_from(quote.rate)
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
        Ok(Self {
            id: quote.id,
            owner_id: quote.owner_id,
            sell_currency: quote.sell_currency,
            sell_amount: quote.sell_amount,
            buy_currency: quote.buy_currency,
            buy_amount: quote.buy_amount,
            fee: quote.fee,
            rate,
            expires_at: quote.expires_at,
            created_at: quote.created_at,
            transaction_id: quote.transaction_id,
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Conversion {
    pub transaction_id: Uuid,
    pub quote_id: Uuid,
    pub sell_currency: String,
    pub sell_amount: i64,
    pub buy_currency: String,
    pub buy_amount: i64,
    pub fee: i64,
    pub rate: Rate,
    pub created_at: DateTime<Utc>,
}

impl TryFrom<dao::ConversionRow> for Conversion {
    type Error = AppError;

    fn try_from(row: dao::ConversionRow) -> Result<Self, Self::Error> {
        let rate = Rate::try_from(row.rate)
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
        Ok(Self {
            transaction_id: row.transaction_id,
            quote_id: row.quote_id,
            sell_currency: row.sell_currency,
            sell_amount: row.sell_amount,
            buy_currency: row.buy_currency,
            buy_amount: row.buy_amount,
            fee: row.fee,
            rate,
            created_at: row.created_at,
        })
    }
}

#[derive(Clone, Debug)]
pub struct ConversionPage {
    pub conversions: Vec<Conversion>,
    pub next_cursor: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Transfer {
    pub transaction_id: Uuid,
    pub from: Uuid,
    pub to: Uuid,
    pub amount: Money,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub struct EntryPage {
    pub entries: Vec<Entry>,
    pub next_cursor: String,
}

#[derive(Clone, Debug)]
pub struct Posting {
    pub account_id: Uuid,
    pub direction: Direction,
    pub amount: i64,
    pub currency: String,
}

#[derive(Clone, Debug)]
pub struct NewTransaction {
    pub description: String,
    pub postings: Vec<Posting>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PostedTransaction {
    pub transaction: dao::Transaction,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Discrepancy {
    pub check: &'static str,
    #[serde(rename = "ref")]
    pub reference: String,
    pub currency: String,
    pub expected: i64,
    pub actual: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Reconciliation {
    pub checks: usize,
    pub discrepancies: Vec<Discrepancy>,
}

#[derive(Clone, Debug)]
pub struct StatementLine {
    pub posted_at: DateTime<Utc>,
    pub transaction_id: Uuid,
    pub description: String,
    /// Money in is positive, money out negative.
    pub amount: i64,
    pub balance: i64,
    pub currency: String,
}

pub const STATEMENT_HEADER: [&str; 6] = [
    "date",
    "description",
    "amount",
    "balance",
    "currency",
    "transaction_id",
];

impl StatementLine {
    /// The line as a CSV record, with amounts in the currency's own minor units.
    pub fn record(&self) -> Result<Vec<String>, AppError> {
        let amount = formatted(self.amount, &self.currency)?;
        let balance = formatted(self.balance, &self.currency)?;
        Ok(vec![
            self.posted_at.to_rfc3339_opts(SecondsFormat::Secs, true),
            cell(&self.description),
            amount,
            balance,
            self.currency.clone(),
            self.transaction_id.to_string(),
        ])
    }
}

fn formatted(amount: i64, currency: &str) -> Result<String, AppError> {
    let currency = Currency::try_from(currency)
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
    fx_format(FxMoney::new(amount, currency))
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))
}

/// A spreadsheet runs a cell that starts with `=`, `+`, `-`, `@`, a tab or
/// a carriage return as a formula; the quote keeps it text.
fn cell(value: &str) -> String {
    match value.chars().next() {
        Some(first) if "=+-@\t\r".contains(first) => format!("'{value}"),
        _ => value.to_owned(),
    }
}
