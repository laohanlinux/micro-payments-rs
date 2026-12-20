//! The transfer service: transfers run as sagas between wallets, with risk
//! decisions and human review.

pub mod config;
pub mod dao;
pub mod domain;
pub mod handler;
mod metrics;
pub mod server;

pub use config::Config;
pub use domain::{
    Assessment, CreateTransfer, Decision, Engine, HoldServiceWallet, Limits, MAX_AMOUNT,
    Orchestrator, Recent, ReviewQueue, ReviewTransfer, RiskScreener, Screener, Service, Signals,
    State, Step, Store, Transfer, Velocity, Verdict, Wallet, WalletDetails, WalletInfo,
};

use payments_shared::db::Migration;

/// Forward-only migrations for the transfer database.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "transfers",
        up: include_str!("../db/migrations/000001_transfers.up.sql"),
        down: include_str!("../db/migrations/000001_transfers.down.sql"),
    },
    Migration {
        version: 2,
        name: "outbox",
        up: include_str!("../db/migrations/000002_outbox.up.sql"),
        down: include_str!("../db/migrations/000002_outbox.down.sql"),
    },
    Migration {
        version: 3,
        name: "trace_context",
        up: include_str!("../db/migrations/000003_trace_context.up.sql"),
        down: include_str!("../db/migrations/000003_trace_context.down.sql"),
    },
    Migration {
        version: 4,
        name: "risk",
        up: include_str!("../db/migrations/000004_risk.up.sql"),
        down: include_str!("../db/migrations/000004_risk.down.sql"),
    },
    Migration {
        version: 5,
        name: "audit_log",
        up: include_str!("../db/migrations/000005_audit_log.up.sql"),
        down: include_str!("../db/migrations/000005_audit_log.down.sql"),
    },
    Migration {
        version: 6,
        name: "outbox_published_idx",
        up: include_str!("../db/migrations/000006_outbox_published_idx.up.sql"),
        down: include_str!("../db/migrations/000006_outbox_published_idx.down.sql"),
    },
    Migration {
        version: 7,
        name: "review_queue_index",
        up: include_str!("../db/migrations/000007_review_queue_index.up.sql"),
        down: include_str!("../db/migrations/000007_review_queue_index.down.sql"),
    },
    Migration {
        version: 8,
        name: "audit_query",
        up: include_str!("../db/migrations/000008_audit_query.up.sql"),
        down: include_str!("../db/migrations/000008_audit_query.down.sql"),
    },
    Migration {
        version: 9,
        name: "transfer_history_index",
        up: include_str!("../db/migrations/000009_transfer_history_index.up.sql"),
        down: include_str!("../db/migrations/000009_transfer_history_index.down.sql"),
    },
];
