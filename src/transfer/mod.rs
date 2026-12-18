//! Transfer service: transfers run as sagas between wallets, with risk
//! decisions and human review.

pub mod config;
pub mod http;
pub mod metrics;
pub mod model;
pub mod risk;
pub mod saga;
pub mod screener;
pub mod state;
pub mod store;
pub mod velocity;
pub mod wallet;

pub use config::Config;
pub use model::{Step, Transfer, Verdict};
pub use risk::{Assessment, Decision, Engine, Limits, Recent, Signals};
pub use saga::Orchestrator;
pub use screener::{RiskScreener, Screener};
pub use state::State;
pub use store::Store;
pub use velocity::Velocity;
pub use wallet::{HoldServiceWallet, Wallet, WalletDetails, WalletInfo};

/// Forward-only migrations for the transfer database.
pub const MIGRATIONS: &[crate::db::Migration] = crate::db::migrations::TRANSFER;
