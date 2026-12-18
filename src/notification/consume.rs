//! Consuming events from NATS JetStream, and dead-lettering what we give up on.

use std::time::Duration;

use async_nats::jetstream::{
    self, AckKind, ErrorCode,
    consumer::{AckPolicy, DeliverPolicy, pull},
    context::GetStreamErrorKind,
    message::Info,
};
use futures_util::StreamExt as _;
use tokio::{sync::watch, task::JoinHandle};
use tracing::Instrument as _;

use crate::{
    db::notification::InsertDeadLetterParams,
    notification::{
        message::{is_permanent, transient},
        notifier::Notifier,
    },
    platform::{
        errors::AppError,
        metrics::{self, CounterVec},
        nats, request_context,
        telemetry::{self, SpanKind},
    },
};

fn dead_letters_metric() -> &'static std::sync::Arc<CounterVec> {
    static DEAD_LETTERS: std::sync::OnceLock<std::sync::Arc<CounterVec>> =
        std::sync::OnceLock::new();
    DEAD_LETTERS.get_or_init(|| {
        metrics::counter_vec(
            "notification_dead_letters_total",
            "Messages we gave up on, and wrote to the dead letters table.",
            &[],
        )
    })
}

/// How long the server waits for our answer before it delivers a message
/// again. Handling one gets half of it.
pub const ACK_WAIT: Duration = Duration::from_secs(30);

/// Connects to the NATS server at `url`. The name shows up in the server's
/// list of connections, so we can tell who's who.
pub async fn connect_nats(url: &str, name: &str) -> Result<async_nats::Client, AppError> {
    async_nats::ConnectOptions::new()
        .name(name)
        .connection_timeout(Duration::from_secs(2))
        .reconnect_delay_callback(|_| Duration::from_secs(1))
        .connect(url)
        .await
        .map_err(|error| transient(format!("nats: connect to {url}: {error}")))
}

/// A running consumer. `stop` stops pulling, finishes the message in hand,
/// and returns when the loop has ended.
pub struct ConsumeHandle {
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl ConsumeHandle {
    pub async fn stop(self) {
        let _ = self.shutdown.send(true);
        let _ = self.task.await;
    }

    pub async fn drain(self) {
        self.stop().await;
    }
}

impl Notifier {
    /// Creates or updates our durable pull consumer on `stream`, and handles
    /// its messages until the returned handle stops.
    pub async fn consume(
        &self,
        jetstream: &jetstream::Context,
        stream_name: &str,
        subjects: &[&str],
    ) -> Result<ConsumeHandle, AppError> {
        let stream = wait_for_stream(jetstream, stream_name).await?;
        let config = pull::Config {
            durable_name: Some("notification".to_owned()),
            description: Some("tells users what happened to their money".to_owned()),
            filter_subjects: subjects
                .iter()
                .map(|subject| (*subject).to_owned())
                .collect(),
            deliver_policy: DeliverPolicy::New,
            ack_policy: AckPolicy::Explicit,
            ack_wait: ACK_WAIT,
            max_deliver: i64::from(self.max_attempts),
            max_ack_pending: 100,
            ..Default::default()
        };
        let consumer = stream
            .create_consumer(config)
            .await
            .map_err(|error| transient(format!("consumer on {stream_name}: {error}")))?;
        let mut messages = Box::pin(
            consumer
                .messages()
                .await
                .map_err(|error| transient(format!("consume {stream_name}: {error}")))?,
        );
        tracing::info!(stream = stream_name, ?subjects, "consuming");

        let (shutdown, mut stopped) = watch::channel(false);
        let notifier = self.clone();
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
                            Ok(message) => notifier.handle_message(&message).await,
                            Err(error) => {
                                tracing::warn!(%error, "jetstream message error");
                            }
                        }
                    }
                }
            }
        });
        Ok(ConsumeHandle { shutdown, task })
    }

    /// Processes one message, and tells the server how it went: done, try
    /// again later, or never again.
    async fn handle_message(&self, message: &async_nats::jetstream::Message) {
        let context = nats::message_context(message);
        let trace = context
            .trace
            .clone()
            .unwrap_or_else(|| telemetry::SpanContext::new(telemetry::should_sample()));
        let mut telemetry_span = telemetry::Span::start(
            format!("process {}", message.subject),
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
        let span = tracing::info_span!("notification", trace_id = %trace_id);
        request_context::scope(context, self.handle_message_inner(message).instrument(span)).await;
        telemetry_span.finish();
    }

    async fn handle_message_inner(&self, message: &async_nats::jetstream::Message) {
        let meta = match message.info() {
            Ok(meta) => meta,
            Err(error) => {
                tracing::error!(
                    subject = %message.subject,
                    %error,
                    "not a jetstream message"
                );
                return;
            }
        };
        let delivered = meta.delivered.max(0) as u64;

        let result = tokio::time::timeout(ACK_WAIT / 2, self.process(&message.payload))
            .await
            .unwrap_or_else(|_| Err(transient("notification processing timed out")));

        match result {
            Ok(()) => {
                if let Err(error) = message.ack().await {
                    tracing::warn!(%error, "ack notification");
                }
            }
            Err(error) if !is_permanent(&error) && delivered < u64::from(self.max_attempts) => {
                let delay = self.backoff(delivered);
                tracing::warn!(
                    stream = meta.stream,
                    seq = meta.stream_sequence,
                    delivery = delivered,
                    in_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                    %error,
                    "notification failed, retrying"
                );
                if let Err(error) = message.ack_with(AckKind::Nak(Some(delay))).await {
                    tracing::warn!(%error, "nak notification");
                }
            }
            Err(error) => {
                tracing::error!(
                    stream = meta.stream,
                    seq = meta.stream_sequence,
                    delivery = delivered,
                    %error,
                    "notification failed for good: dead letter"
                );
                self.dead_letter(&meta, message, error).await;
            }
        }
    }

    /// Keeps a message we gave up on, and tells the server to stop delivering it.
    async fn dead_letter(
        &self,
        meta: &Info<'_>,
        message: &async_nats::jetstream::Message,
        cause: AppError,
    ) {
        let params = InsertDeadLetterParams {
            stream: meta.stream.to_owned(),
            seq: meta.stream_sequence as i64,
            subject: message.subject.to_string(),
            payload: message.payload.to_vec(),
            error: cause.to_string(),
            deliveries: meta.delivered as i32,
        };
        if let Err(error) = self.store.dead_letter(params).await {
            // Not kept: let the server deliver it again, if it still will.
            tracing::error!(%error, "keep dead letter");
            if let Err(error) = message.ack_with(AckKind::Nak(None)).await {
                tracing::warn!(%error, "nak notification");
            }
            return;
        }
        dead_letters_metric().inc(&[]);
        if let Err(error) = message.ack_with(AckKind::Term).await {
            tracing::warn!(%error, "term notification");
        }
    }

    /// Doubles with each delivery, up to a minute, with jitter.
    pub fn backoff(&self, delivery: u64) -> Duration {
        let delivery = delivery.max(1);
        let shift = (delivery - 1).min(16) as u32;
        let base_ms = u64::try_from(self.backoff.as_millis()).unwrap_or(u64::MAX);
        let delay_ms = base_ms.saturating_mul(1_u64 << shift).min(60_000);
        let half = delay_ms / 2;
        let jitter = if half > 0 {
            rand::Rng::random_range(&mut rand::rng(), 0..=half)
        } else {
            0
        };
        Duration::from_millis(half + jitter)
    }
}

async fn wait_for_stream(
    jetstream: &jetstream::Context,
    name: &str,
) -> Result<async_nats::jetstream::stream::Stream, AppError> {
    loop {
        match jetstream.get_stream(name).await {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                let not_found = matches!(
                    error.kind(),
                    GetStreamErrorKind::JetStream(inner)
                        if inner.error_code() == ErrorCode::STREAM_NOT_FOUND
                );
                if !not_found {
                    return Err(transient(format!("nats: stream {name}: {error}")));
                }
                tracing::info!(stream = name, "waiting for stream");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}
