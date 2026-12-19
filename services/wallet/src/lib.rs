//! The wallet service: accounts, ledger postings, holds, FX quotes, and reports.

pub mod config;
pub mod dao;
pub mod domain;
pub mod handler;
pub mod jobs;
pub mod server;

pub use config::Config;
pub use domain::{MAX_AMOUNT, Money, Service, Store};

use payments_shared::db::Migration;

/// Forward-only migrations for the wallet database.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "init_ledger",
        up: include_str!("../db/migrations/000001_init_ledger.up.sql"),
        down: include_str!("../db/migrations/000001_init_ledger.down.sql"),
    },
    Migration {
        version: 2,
        name: "wallets",
        up: include_str!("../db/migrations/000002_wallets.up.sql"),
        down: include_str!("../db/migrations/000002_wallets.down.sql"),
    },
    Migration {
        version: 3,
        name: "idempotency_keys",
        up: include_str!("../db/migrations/000003_idempotency_keys.up.sql"),
        down: include_str!("../db/migrations/000003_idempotency_keys.down.sql"),
    },
    Migration {
        version: 4,
        name: "outbox",
        up: include_str!("../db/migrations/000004_outbox.up.sql"),
        down: include_str!("../db/migrations/000004_outbox.down.sql"),
    },
    Migration {
        version: 5,
        name: "holds",
        up: include_str!("../db/migrations/000005_holds.up.sql"),
        down: include_str!("../db/migrations/000005_holds.down.sql"),
    },
    Migration {
        version: 6,
        name: "trace_context",
        up: include_str!("../db/migrations/000006_trace_context.up.sql"),
        down: include_str!("../db/migrations/000006_trace_context.down.sql"),
    },
    Migration {
        version: 7,
        name: "fx",
        up: include_str!("../db/migrations/000007_fx.up.sql"),
        down: include_str!("../db/migrations/000007_fx.down.sql"),
    },
    Migration {
        version: 8,
        name: "job_runs",
        up: include_str!("../db/migrations/000008_job_runs.up.sql"),
        down: include_str!("../db/migrations/000008_job_runs.down.sql"),
    },
    Migration {
        version: 9,
        name: "append_only",
        up: include_str!("../db/migrations/000009_append_only.up.sql"),
        down: include_str!("../db/migrations/000009_append_only.down.sql"),
    },
    Migration {
        version: 10,
        name: "entries_by_time",
        up: include_str!("../db/migrations/000010_entries_by_time.up.sql"),
        down: include_str!("../db/migrations/000010_entries_by_time.down.sql"),
    },
    Migration {
        version: 11,
        name: "outbox_published_idx",
        up: include_str!("../db/migrations/000011_outbox_published_idx.up.sql"),
        down: include_str!("../db/migrations/000011_outbox_published_idx.down.sql"),
    },
];

/// The daily ledger reconciliation, as a scheduled job.
pub fn reconcile_job(
    store: Store,
    every: std::time::Duration,
    at: std::time::Duration,
) -> jobs::Job {
    jobs::Job {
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
                    .map_err(payments_shared::platform::errors::AppError::internal)
            })
        }),
    }
}
