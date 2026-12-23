//! Shared NATS JetStream helpers for event-consuming services.
//!
//! Event transport stays on JetStream rather than going through rust-micro's
//! generic broker: the broker is core NATS pub/sub and cannot express durable
//! consumers, stream delivery metadata, or ack/nak/term semantics.

use std::{future::Future, time::Duration};

use async_nats::jetstream::{
    self, ErrorCode as JetStreamErrorCode,
    consumer::pull::{self, MessagesErrorKind},
    context::GetStreamErrorKind,
    stream::Stream as JetStreamStream,
};
use futures_util::StreamExt as _;
use tokio::{sync::watch, task::JoinHandle};

use crate::platform::{
    errors::{AppError, ErrorCode},
    request_context::{self, RequestContext},
    telemetry::SpanContext,
};

const RECONNECT_INITIAL: Duration = Duration::from_millis(200);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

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
    let mut wait = Duration::from_secs(1);
    let mut announced = false;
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
                if !announced {
                    tracing::info!(stream = name, "waiting for stream");
                    announced = true;
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(RECONNECT_MAX);
            }
        }
    }
}

/// Creates the durable pull consumer on `stream` and starts its message
/// iterator. Reuses the consumer when it already exists.
pub async fn pull_messages(
    stream_name: &str,
    stream: &JetStreamStream,
    config: pull::Config,
) -> Result<pull::Stream, AppError> {
    let consumer = stream.create_consumer(config).await.map_err(|error| {
        AppError::new(
            ErrorCode::Transient,
            format!("nats: consumer on {stream_name}: {error}"),
        )
    })?;
    consumer.messages().await.map_err(|error| {
        AppError::new(
            ErrorCode::Transient,
            format!("nats: consume {stream_name}: {error}"),
        )
    })
}

/// Opens the stream by name, creates the durable pull consumer, and starts
/// its message iterator.
pub async fn open_pull_consumer(
    jetstream: &jetstream::Context,
    stream_name: &str,
    config: pull::Config,
) -> Result<pull::Stream, AppError> {
    let stream = jetstream.get_stream(stream_name).await.map_err(|error| {
        AppError::new(
            ErrorCode::Transient,
            format!("nats: stream {stream_name}: {error}"),
        )
    })?;
    pull_messages(stream_name, &stream, config).await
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

/// Supervises a durable pull consumer. When its message iterator ends or
/// fails, the consumer is reopened with capped exponential backoff until it
/// recovers or `ConsumeHandle::stop` is called.
pub fn supervise_consumer<H, Fut>(
    jetstream: jetstream::Context,
    stream_name: String,
    config: pull::Config,
    initial: pull::Stream,
    mut handle: H,
) -> ConsumeHandle
where
    H: FnMut(jetstream::Message) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let durable = config.durable_name.clone().unwrap_or_default();
    let (shutdown, mut stopped) = watch::channel(false);
    let task = tokio::spawn(async move {
        let mut pending = Some(initial);
        let mut backoff = RECONNECT_INITIAL;
        loop {
            let mut messages = match pending.take() {
                Some(messages) => messages,
                None => loop {
                    if wait_or_stopped(&mut stopped, backoff).await {
                        return;
                    }
                    let opened = tokio::select! {
                        _ = wait_for_stop(&mut stopped) => return,
                        result = open_pull_consumer(&jetstream, &stream_name, config.clone()) => result,
                    };
                    match opened {
                        Ok(messages) => {
                            tracing::info!(
                                stream = %stream_name,
                                consumer = %durable,
                                "nats consumer reconnected"
                            );
                            break messages;
                        }
                        Err(error) => {
                            tracing::warn!(
                                stream = %stream_name,
                                consumer = %durable,
                                %error,
                                "nats consumer reconnect failed"
                            );
                            backoff = (backoff * 2).min(RECONNECT_MAX);
                        }
                    }
                },
            };
            loop {
                tokio::select! {
                    _ = wait_for_stop(&mut stopped) => return,
                    next = messages.next() => match next {
                        Some(Ok(message)) => {
                            backoff = RECONNECT_INITIAL;
                            handle(message).await;
                        }
                        Some(Err(error)) => {
                            tracing::warn!(
                                stream = %stream_name,
                                consumer = %durable,
                                terminal = is_terminal(&error),
                                %error,
                                "nats consumer stream failed, reconnecting"
                            );
                            break;
                        }
                        None => {
                            tracing::warn!(
                                stream = %stream_name,
                                consumer = %durable,
                                "nats consumer stream ended, reconnecting"
                            );
                            break;
                        }
                    }
                }
            }
        }
    });
    ConsumeHandle::new(shutdown, task)
}

fn is_terminal(error: &pull::MessagesError) -> bool {
    matches!(
        error.kind(),
        MessagesErrorKind::ConsumerDeleted
            | MessagesErrorKind::PushBasedConsumer
            | MessagesErrorKind::RequestLimitExceeded
    )
}

async fn wait_for_stop(stopped: &mut watch::Receiver<bool>) {
    loop {
        if *stopped.borrow() {
            return;
        }
        if stopped.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_or_stopped(stopped: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        _ = wait_for_stop(stopped) => true,
        _ = tokio::time::sleep(duration) => false,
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
