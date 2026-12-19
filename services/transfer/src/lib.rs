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
    Orchestrator, Recent, RiskScreener, Screener, Service, Signals, State, Step, Store, Transfer,
    Velocity, Verdict, Wallet, WalletDetails, WalletInfo,
};

/// Forward-only migrations for the transfer database.
pub const MIGRATIONS: &[micro_payments_rs::db::Migration] =
    micro_payments_rs::db::migrations::TRANSFER;
