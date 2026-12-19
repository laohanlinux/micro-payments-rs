//! Wallet's domain: accounts, ledger postings, holds, FX quotes, and reports.

pub mod events;
pub mod fx;
pub mod model;
pub mod service;
pub mod store;

pub use model::Money;
pub use service::{DEFAULT_PAGE_SIZE, MAX_AMOUNT, MAX_PAGE_SIZE, QuoteRequest, Service};
pub use store::Store;
