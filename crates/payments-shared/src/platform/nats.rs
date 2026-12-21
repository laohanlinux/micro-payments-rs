//! Shared NATS JetStream helpers for event-consuming services.
//!
//! Event transport stays on JetStream rather than going through rust-micro's
//! generic broker: the broker is core NATS pub/sub and cannot express durable
//! consumers, stream delivery metadata, or ack/nak/term semantics.

use std::time::Duration;

use async_nats::jetstream::{self, ErrorCode as JetStreamErrorCode, context::GetStreamErrorKind};
use tokio::{sync::watch, task::JoinHandle};

use crate::platform::{
    errors::{AppError, ErrorCode},
    request_context::{self, RequestContext},
    telemetry::SpanContext,
};

/// Connects to the NATS server at `url`. The name shows up in the server's
/// list of connections, so we can tell who's who.
pub async fn connect(url: &str, name: &str) -> Result<async_nats::Client, AppError> {
    async_nats::ConnectOptions::new()
        .name(name)
        .connection_timeout(Duration::from_secs(2))
        .reconnect_delay_callback(|_| Duration::from_secs(1))
        .connect(url)
        .await
        .map_err(|error| {
            AppError::new(
                ErrorCode::Transient,
                format!("nats: connect to {url}: {error}"),
            )
        })
}

/// Waits until the stream called `name` exists. The service that publishes to
/// it creates it when it starts, and services start in no particular order.
pub async fn wait_for_stream(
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
                        if inner.error_code() == JetStreamErrorCode::STREAM_NOT_FOUND
                );
                if !not_found {
                    return Err(AppError::new(
                        ErrorCode::Transient,
                        format!("nats: stream {name}: {error}"),
                    ));
                }
                tracing::info!(stream = name, "waiting for stream");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// A running consumer. `stop` stops pulling, finishes the message in hand,
/// and returns when the loop has ended.
pub struct ConsumeHandle {
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl ConsumeHandle {
    pub fn new(shutdown: watch::Sender<bool>, task: JoinHandle<()>) -> Self {
        Self { shutdown, task }
    }

    pub async fn stop(self) {
        let _ = self.shutdown.send(true);
        let _ = self.task.await;
    }

    pub async fn drain(self) {
        self.stop().await;
    }
}

/// Creates or updates a stream, so every instance can call it at startup.
pub async fn ensure_stream(
    jetstream: &jetstream::Context,
    config: jetstream::stream::Config,
) -> Result<(), AppError> {
    let name = config.name.clone();
    let subjects = config.subjects.clone();
    let info = jetstream
        .create_or_update_stream(config)
        .await
        .map_err(|error| AppError::internal(error).context(format!("nats: stream {name}")))?;
    tracing::info!(
        stream = %name,
        ?subjects,
        messages = info.state.messages,
        "stream ready"
    );
    Ok(())
}

/// The trace context carried in a JetStream message's headers, if any.
pub fn message_trace(message: &jetstream::Message) -> Option<SpanContext> {
    let headers = message.message.headers.as_ref()?;
    SpanContext::parse(headers.get("traceparent")?.as_str())
}

/// A request context continuing the message's trace, for consumer logs and
/// any events the consumer writes.
pub fn message_context(message: &jetstream::Message) -> RequestContext {
    request_context::from_trace(message_trace(message), String::new(), String::new())
}
