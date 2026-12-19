//! The wallet service: accounts, ledger postings, holds, FX quotes, and reports.

pub mod config;
pub mod dao;
pub mod domain;
pub mod handler;
pub mod server;

pub use config::Config;
pub use domain::{MAX_AMOUNT, Money, Service, Store};

/// Forward-only migrations for the wallet database.
pub const MIGRATIONS: &[micro_payments_rs::db::Migration] =
    micro_payments_rs::db::migrations::WALLET;

/// The daily ledger reconciliation, as a scheduled job.
pub fn reconcile_job(
    store: Store,
    every: std::time::Duration,
    at: std::time::Duration,
) -> micro_payments_rs::platform::jobs::Job {
    micro_payments_rs::platform::jobs::Job {
        name: "reconcile".to_owned(),
        every,
        at,
        run: std::sync::Arc::new(move || {
            let store = store.clone();
            Box::pin(async move {
                let reconciliation = store.reconcile().await?;
                for discrepancy in &reconciliation.discrepancies {
                    tracing::error!(
                        check = discrepancy.check,
                        reference = %discrepancy.reference,
                        currency = %discrepancy.currency,
                        expected = discrepancy.expected,
                        actual = discrepancy.actual,
                        "ledger discrepancy"
                    );
                }
                serde_json::to_value(&reconciliation)
                    .map_err(micro_payments_rs::platform::errors::AppError::internal)
            })
        }),
    }
}
