use std::collections::BTreeMap;

use thiserror::Error;

use crate::money::{Currency, Money};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Debit,
    Credit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Posting<Id> {
    account: Id,
    direction: Direction,
    amount: Money,
}

impl<Id> Posting<Id> {
    pub const fn new(account: Id, direction: Direction, amount: Money) -> Self {
        Self {
            account,
            direction,
            amount,
        }
    }

    pub const fn account(&self) -> &Id {
        &self.account
    }

    pub const fn direction(&self) -> Direction {
        self.direction
    }

    pub const fn amount(&self) -> Money {
        self.amount
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewTransaction<Id> {
    postings: Vec<Posting<Id>>,
}

impl<Id> NewTransaction<Id> {
    pub fn new(postings: Vec<Posting<Id>>) -> Self {
        Self { postings }
    }

    pub fn postings(&self) -> &[Posting<Id>] {
        &self.postings
    }

    pub fn validate(&self) -> Result<(), LedgerError> {
        if self.postings.is_empty() {
            return Err(LedgerError::Empty);
        }

        let mut totals: BTreeMap<Currency, (i128, i128)> = BTreeMap::new();
        for posting in &self.postings {
            let amount = posting.amount.minor();
            if amount <= 0 {
                return Err(LedgerError::NonPositiveAmount);
            }

            let currency = posting.amount.currency();
            let (debits, credits) = totals.entry(currency).or_default();
            let total = match posting.direction {
                Direction::Debit => debits,
                Direction::Credit => credits,
            };
            *total = total
                .checked_add(i128::from(amount))
                .ok_or(LedgerError::Overflow(currency))?;
        }

        for (currency, (debits, credits)) in totals {
            if debits != credits {
                return Err(LedgerError::Unbalanced(currency));
            }
        }

        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum LedgerError {
    #[error("a ledger transaction needs at least one posting")]
    Empty,
    #[error("ledger posting amounts must be positive")]
    NonPositiveAmount,
    #[error("ledger totals overflow for {0}")]
    Overflow(Currency),
    #[error("ledger is unbalanced for {0}")]
    Unbalanced(Currency),
}
