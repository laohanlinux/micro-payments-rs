//! Wallet service: accounts, ledger postings, holds, FX quotes, and reports.

pub mod config;
pub mod events;
pub mod fx;
pub mod grpc;
pub mod http;
pub mod model;
pub mod service;
pub mod store;

pub use config::Config;
pub use model::Money;
pub use service::{MAX_AMOUNT, Service};
pub use store::Store;

/// Forward-only migrations for the wallet database.
pub const MIGRATIONS: &[crate::db::Migration] = crate::db::migrations::WALLET;

/// The daily ledger reconciliation, as a scheduled job.
pub fn reconcile_job(
    store: Store,
    every: std::time::Duration,
    at: std::time::Duration,
) -> crate::platform::jobs::Job {
    crate::platform::jobs::Job {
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
                    .map_err(crate::platform::errors::AppError::internal)
            })
        }),
    }
}
