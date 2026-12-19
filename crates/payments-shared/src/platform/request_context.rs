//! Request-scoped values: the request ID, the trace context, and the calling
//! service. They follow a request through awaits, so logs, errors, audit rows
//! and outbox events can all say where it came from.

use std::future::Future;

use tokio::task_local;

use crate::platform::telemetry::SpanContext;

/// What we know about the request being handled.
#[derive(Clone, Debug, Default)]
pub struct RequestContext {
    /// The validated `X-Request-ID`, or a fresh one.
    pub request_id: String,
    /// The request's W3C trace context, if tracing is on.
    pub trace: Option<SpanContext>,
    /// The span that started this request's span, for OTLP export.
    pub parent_span_id: Option<[u8; 8]>,
    /// The calling service's name, from its mTLS certificate.
    pub peer: String,
}

task_local! {
    static CURRENT: RequestContext;
}

/// Runs `future` with `context` as the current request's context.
pub async fn scope<F: Future>(context: RequestContext, future: F) -> F::Output {
    CURRENT.scope(context, future).await
}

/// The current request's context, when called inside [`scope`].
pub fn current() -> Option<RequestContext> {
    CURRENT.try_with(Clone::clone).ok()
}

pub fn request_id() -> String {
    current()
        .map(|context| context.request_id)
        .unwrap_or_default()
}

pub fn trace() -> Option<SpanContext> {
    current().and_then(|context| context.trace)
}

pub fn trace_id_hex() -> String {
    trace()
        .map(|trace| trace.trace_id_hex())
        .unwrap_or_default()
}

pub fn peer() -> String {
    current().map(|context| context.peer).unwrap_or_default()
}

/// Runs `future` with the current context's peer set to `peer`.
pub async fn with_peer<F: Future>(peer: String, future: F) -> F::Output {
    let mut context = current().unwrap_or_default();
    context.peer = peer;
    CURRENT.scope(context, future).await
}

/// The current trace context as an outbox `trace_context` value.
pub fn trace_carrier() -> serde_json::Value {
    crate::platform::telemetry::carry_value(trace().as_ref())
}

/// A context continuing the trace in `parent`, or starting a new trace.
pub fn from_trace(
    parent: Option<SpanContext>,
    request_id: impl Into<String>,
    peer: impl Into<String>,
) -> RequestContext {
    let parent_span_id = parent.as_ref().map(|parent| parent.span_id);
    let trace = parent
        .map(|parent| parent.child())
        .unwrap_or_else(|| SpanContext::new(crate::platform::telemetry::should_sample()));
    RequestContext {
        request_id: request_id.into(),
        trace: Some(trace),
        parent_span_id,
        peer: peer.into(),
    }
}
