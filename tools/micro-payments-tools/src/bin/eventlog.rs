//! Command eventlog prints the wallet's events as they happen. It's a durable
//! consumer: stop it, and it picks up where it left off when it's back.

use std::{error::Error, time::Duration};

use async_nats::jetstream::{
    AckKind,
    consumer::{AckPolicy, DeliverPolicy, pull},
};
use futures_util::StreamExt as _;
use micro_payments_rs::{
    events,
    platform::{config::LogFormat, nats, runtime},
};
use tracing::Level;

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("eventlog: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    runtime::init_logging(Level::INFO, LogFormat::Text);
    let url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".to_owned());
    let client = nats::connect(&url, "eventlog").await?;
    let jetstream = async_nats::jetstream::new(client);

    let stream = nats::wait_for_stream(&jetstream, events::wallet::STREAM).await?;
    let config = pull::Config {
        durable_name: Some("eventlog".to_owned()),
        description: Some("prints wallet events, for development".to_owned()),
        filter_subjects: vec!["wallet.events.>".to_owned()],
        deliver_policy: DeliverPolicy::All,
        ack_policy: AckPolicy::Explicit,
        ack_wait: Duration::from_secs(30),
        max_deliver: 5,
        ..Default::default()
    };
    let consumer = stream.create_consumer(config).await?;
    let mut messages = Box::pin(consumer.messages().await?);
    tracing::info!(consumer = "eventlog", "waiting for wallet events");

    let shutdown = runtime::shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            next = messages.next() => {
                let Some(item) = next else { break; };
                let message = match item {
                    Ok(message) => message,
                    Err(error) => {
                        tracing::warn!(%error, "jetstream message error");
                        continue;
                    }
                };
                let event: events::Envelope = match serde_json::from_slice(&message.payload) {
                    Ok(event) => event,
                    Err(error) => {
                        tracing::error!(subject = %message.subject, %error, "bad event, skipping it");
                        let _ = message.ack_with(AckKind::Term).await;
                        continue;
                    }
                };
                let meta = match message.info() {
                    Ok(meta) => meta,
                    Err(_) => continue,
                };
                println!(
                    "#{} {} {} about {} (delivery {})",
                    meta.stream_sequence,
                    event.occurred_at.format("%H:%M:%S"),
                    event.event_type,
                    event.aggregate_id,
                    meta.delivered
                );
                if let Err(error) = message.ack().await {
                    tracing::warn!(%error, "ack event");
                }
            }
        }
    }
    Ok(())
}
