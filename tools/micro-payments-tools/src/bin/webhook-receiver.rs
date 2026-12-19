//! Command webhook-receiver is the other side of our webhooks: a small
//! server, like a merchant would run, that verifies every delivery, and
//! handles each event once.

use std::{error::Error, time::Duration};

use micro_payments_rs::{
    platform::{config::LogFormat, runtime},
    webhook,
};
use tracing::Level;

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("webhook-receiver: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let secret = match std::env::var("WEBHOOK_SECRET") {
        Ok(secret) if !secret.trim().is_empty() => secret,
        _ => {
            eprintln!("WEBHOOK_SECRET is required: the secret you got with your endpoint");
            std::process::exit(1);
        }
    };
    runtime::init_logging(Level::INFO, LogFormat::Text);
    let addr = std::env::var("WEBHOOK_RECEIVER_ADDR").unwrap_or_else(|_| ":8090".to_owned());
    tracing::info!(%addr, "webhook receiver listening");
    runtime::serve(
        &addr,
        webhook::receiver::router(secret),
        Duration::from_secs(10),
        runtime::shutdown_signal(),
    )
    .await?;
    Ok(())
}
