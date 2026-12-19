//! Turning transfer events into webhook deliveries, one per endpoint that
//! wants them.

use std::{sync::Arc, time::Duration};

use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, DeliverPolicy, pull},
};
use chrono::{DateTime, Utc};
use futures_util::StreamExt as _;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;
use tracing::Instrument as _;
use uuid::Uuid;

use micro_payments_rs::{
    events::{self, transfer as transfer_events},
    platform::{
        errors::AppError,
        nats::{self, ConsumeHandle, wait_for_stream},
        request_context,
        telemetry::{self, SpanKind},
    },
};
use sqlx::PgPool;

use crate::dao::{self as dbw, FanOutParams};

/// How long the server waits for our answer before it delivers a message
/// again.
const ACK_WAIT: Duration = Duration::from_secs(30);

/// What a receiver gets: the event, in an envelope of our own, which stays
/// the same whatever changes inside our system.
#[derive(Debug, Clone, Serialize)]
pub struct Payload {
    pub id: Uuid,
    #[serde(rename = "type")]
    pub event_type: String,
    pub created_at: DateTime<Utc>,
    pub data: Value,
}

fn undecodable(message: impl Into<String>) -> AppError {
    AppError::rule("undecodable", message.into())
}

fn is_undecodable(error: &AppError) -> bool {
    error.code() == "undecodable"
}

/// Turns transfer events into deliveries, one for each endpoint that wants
/// them. It's a durable consumer, like the notification service's.
#[derive(Clone)]
pub struct FanOut {
    pool: PgPool,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Attempts before NATS stops redelivering a poison event.
    pub max_deliver: i64,
}

impl FanOut {
    pub fn new(pool: PgPool, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            pool,
            wake,
            max_deliver: 10,
        }
    }

    /// Starts the durable consumer on the TRANSFER stream.
    pub async fn consume(&self, jetstream: &jetstream::Context) -> Result<ConsumeHandle, AppError> {
        let stream = wait_for_stream(jetstream, transfer_events::STREAM).await?;
        let config = pull::Config {
            durable_name: Some("webhook".to_owned()),
            description: Some("turns transfer events into webhook deliveries".to_owned()),
            filter_subjects: vec!["transfer.events.>".to_owned()],
            deliver_policy: DeliverPolicy::New,
            ack_policy: AckPolicy::Explicit,
            ack_wait: ACK_WAIT,
            max_deliver: self.max_deliver,
            ..Default::default()
        };
        let consumer = stream.create_consumer(config).await.map_err(|error| {
            AppError::request(
                503,
                "transient",
                format!("consumer on {}: {error}", transfer_events::STREAM),
            )
        })?;
        let mut messages = Box::pin(consumer.messages().await.map_err(|error| {
            AppError::request(
                503,
                "transient",
                format!("consume {}: {error}", transfer_events::STREAM),
            )
        })?);
        let (shutdown, mut stopped) = watch::channel(false);
        let fanout = self.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stopped.changed() => {
                        if *stopped.borrow() {
                            break;
                        }
                    }
                    next = messages.next() => {
                        let Some(item) = next else {
                            break;
                        };
                        match item {
                            Ok(message) => fanout.handle(&message).await,
                            Err(error) => {
                                tracing::warn!(%error, "jetstream message error");
                            }
                        }
                    }
                }
            }
        });
        Ok(ConsumeHandle::new(shutdown, task))
    }

    async fn handle(&self, message: &async_nats::jetstream::Message) {
        let context = nats::message_context(message);
        let trace = context
            .trace
            .clone()
            .unwrap_or_else(|| telemetry::SpanContext::new(telemetry::should_sample()));
        let mut telemetry_span = telemetry::Span::start(
            format!("fan out {}", message.subject),
            SpanKind::Consumer,
            &trace,
            context.parent_span_id,
        )
        .attribute("messaging.system", "nats")
        .attribute("messaging.destination.name", message.subject.to_string());
        if let Ok(meta) = message.info() {
            telemetry_span.set_attribute("messaging.jetstream.stream", meta.stream.to_owned());
            telemetry_span.set_attribute(
                "messaging.jetstream.sequence",
                meta.stream_sequence.to_string(),
            );
        }
        let trace_id = trace.trace_id_hex();
        let span = tracing::info_span!("webhook_fanout", trace_id = %trace_id);
        request_context::scope(context, self.handle_inner(message).instrument(span)).await;
        telemetry_span.finish();
    }

    async fn handle_inner(&self, message: &async_nats::jetstream::Message) {
        let result = tokio::time::timeout(Duration::from_secs(15), self.fan_out(&message.payload))
            .await
            .unwrap_or_else(|_| Err(AppError::request(503, "transient", "fan out timed out")));
        match result {
            Ok(count) => {
                if count > 0 {
                    (self.wake)();
                }
                if let Err(error) = message.ack().await {
                    tracing::warn!(%error, "ack event");
                }
            }
            Err(error) if is_undecodable(&error) => {
                tracing::error!(
                    subject = %message.subject,
                    %error,
                    "dropping event"
                );
                if let Err(error) = message.ack_with(async_nats::jetstream::AckKind::Term).await {
                    tracing::warn!(%error, "term event");
                }
            }
            Err(error) => {
                tracing::warn!(
                    subject = %message.subject,
                    %error,
                    "fan out failed, retrying"
                );
                if let Err(error) = message
                    .ack_with(async_nats::jetstream::AckKind::Nak(Some(
                        Duration::from_secs(5),
                    )))
                    .await
                {
                    tracing::warn!(%error, "nak event");
                }
            }
        }
    }

    /// Writes the deliveries for one event. The same event, delivered again
    /// by NATS, finds its deliveries already there, and writes nothing.
    pub async fn fan_out(&self, data: &[u8]) -> Result<i64, AppError> {
        let event: events::Envelope = serde_json::from_slice(data)
            .map_err(|error| undecodable(format!("decode event: {error}")))?;
        let transfer: transfer_events::Transfer = serde_json::from_value(event.data.clone())
            .map_err(|error| undecodable(format!("{}: {error}", event.event_type)))?;
        let payload = serde_json::to_vec(&Payload {
            id: event.id,
            event_type: event.event_type.clone(),
            created_at: event.occurred_at,
            data: event.data,
        })
        .map_err(AppError::internal)?;
        let affected = dbw::fan_out(
            &self.pool,
            FanOutParams {
                user_id: transfer.user_id,
                event_id: event.id,
                event_type: event.event_type,
                payload,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("fan out"))?;
        i64::try_from(affected)
            .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))
    }
}
