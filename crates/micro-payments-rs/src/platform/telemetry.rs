//! Trace context propagation in the W3C format, and OTLP/HTTP span export.
//!
//! Trace context travels in `traceparent`/`tracestate` headers, gRPC metadata,
//! and the `trace_context` column of the outbox. When
//! `OTEL_EXPORTER_OTLP_ENDPOINT` (or `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`) is
//! set, finished spans are batched and posted as OTLP/HTTP JSON.

use std::{
    collections::BTreeMap,
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::sync::{mpsc, oneshot};

use crate::platform::errors::AppError;

pub type Carrier = BTreeMap<String, String>;

/// A W3C trace context: 16-byte trace ID, 8-byte parent span ID, flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpanContext {
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub sampled: bool,
}

impl SpanContext {
    /// A fresh root context. `sampled` says whether its trace is kept.
    pub fn new(sampled: bool) -> Self {
        let mut trace_id = [0_u8; 16];
        let mut span_id = [0_u8; 8];
        loop {
            getrandom::fill(&mut trace_id)
                .expect("the operating system random source is unavailable");
            if trace_id.iter().any(|byte| *byte != 0) {
                break;
            }
        }
        loop {
            getrandom::fill(&mut span_id)
                .expect("the operating system random source is unavailable");
            if span_id.iter().any(|byte| *byte != 0) {
                break;
            }
        }
        Self {
            trace_id,
            span_id,
            sampled,
        }
    }

    /// Parses a `traceparent` header value.
    pub fn parse(value: &str) -> Option<Self> {
        let mut fields = value.split('-');
        let version = fields.next()?;
        let trace = fields.next()?;
        let span = fields.next()?;
        let flags = fields.next()?;
        if fields.next().is_some()
            || version.len() != 2
            || !version.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        if trace.len() != 32 || span.len() != 16 || flags.len() != 2 {
            return None;
        }
        if !trace.bytes().all(|b| b.is_ascii_hexdigit())
            || !span.bytes().all(|b| b.is_ascii_hexdigit())
            || !flags.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        let trace_id = hex16(trace)?;
        let span_id = hex8(span)?;
        if trace_id.iter().all(|byte| *byte == 0) || span_id.iter().all(|byte| *byte == 0) {
            return None;
        }
        let sampled = u8::from_str_radix(flags, 16).ok()? & 1 == 1;
        Some(Self {
            trace_id,
            span_id,
            sampled,
        })
    }

    /// Formats the context as a `traceparent` header value.
    pub fn traceparent(&self) -> String {
        let flags = if self.sampled { "01" } else { "00" };
        format!("00-{}-{}-{flags}", hex(&self.trace_id), hex(&self.span_id))
    }

    /// A child span: the same trace, and a new span ID.
    pub fn child(&self) -> Self {
        let mut span_id = [0_u8; 8];
        loop {
            getrandom::fill(&mut span_id)
                .expect("the operating system random source is unavailable");
            if span_id.iter().any(|byte| *byte != 0) {
                break;
            }
        }
        Self {
            trace_id: self.trace_id,
            span_id,
            sampled: self.sampled,
        }
    }

    pub fn trace_id_hex(&self) -> String {
        hex(&self.trace_id)
    }

    pub fn span_id_hex(&self) -> String {
        hex(&self.span_id)
    }
}

/// The share of new traces to sample: all in development, one in ten in
/// production, unless configured otherwise.
static SAMPLE_RATIO: OnceLock<f64> = OnceLock::new();

pub fn set_sample_ratio(ratio: f64) {
    let _ = SAMPLE_RATIO.set(ratio.clamp(0.0, 1.0));
}

pub fn sample_ratio() -> f64 {
    *SAMPLE_RATIO.get().unwrap_or(&1.0)
}

/// Decides whether a new root trace should be kept.
pub fn should_sample() -> bool {
    let ratio = sample_ratio();
    if ratio >= 1.0 {
        return true;
    }
    if ratio <= 0.0 {
        return false;
    }
    use rand::Rng as _;
    rand::rng().random::<f64>() < ratio
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn hex16(value: &str) -> Option<[u8; 16]> {
    let mut out = [0_u8; 16];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn hex8(value: &str) -> Option<[u8; 8]> {
    let mut out = [0_u8; 8];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Writes `context` into `carrier` as `traceparent`.
pub fn inject(context: &SpanContext, carrier: &mut Carrier) {
    carrier.insert("traceparent".to_owned(), context.traceparent());
}

/// Reads the context from `carrier`, if it has a valid `traceparent`.
pub fn extract(carrier: &Carrier) -> Option<SpanContext> {
    carrier
        .get("traceparent")
        .and_then(|value| SpanContext::parse(value))
}

/// Returns a carrier with `context`, to keep with work that happens later.
pub fn carry(context: &SpanContext) -> Carrier {
    let mut carrier = Carrier::new();
    inject(context, &mut carrier);
    carrier
}

/// The JSON form kept in the outbox's `trace_context` column.
pub fn carry_value(context: Option<&SpanContext>) -> serde_json::Value {
    match context {
        Some(context) => {
            serde_json::to_value(carry(context)).unwrap_or_else(|_| serde_json::json!({}))
        }
        None => serde_json::json!({}),
    }
}

/// Reads a carrier from the JSON stored in `trace_context`.
pub fn carrier_from_value(value: &serde_json::Value) -> Carrier {
    let mut carrier = Carrier::new();
    if let Some(map) = value.as_object() {
        for (key, value) in map {
            if let Some(text) = value.as_str() {
                carrier.insert(key.clone(), text.to_owned());
            }
        }
    }
    carrier
}

/// The kind of a span, as OTLP names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Internal,
    Server,
    Client,
    Producer,
    Consumer,
}

impl SpanKind {
    fn otlp(self) -> i32 {
        match self {
            Self::Internal => 1,
            Self::Server => 2,
            Self::Client => 3,
            Self::Producer => 4,
            Self::Consumer => 5,
        }
    }
}

/// How a span ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpanStatus {
    Unset,
    Ok,
    Error(String),
}

#[derive(Clone, Debug)]
struct SpanData {
    trace_id: [u8; 16],
    span_id: [u8; 8],
    parent_span_id: Option<[u8; 8]>,
    name: String,
    kind: SpanKind,
    start_unix_nanos: u64,
    end_unix_nanos: u64,
    attributes: Vec<(String, String)>,
    status: SpanStatus,
}

/// A span being recorded. Finishing it sends it to the OTLP exporter, when
/// one is configured and the trace is sampled.
pub struct Span {
    enabled: bool,
    trace_id: [u8; 16],
    span_id: [u8; 8],
    parent_span_id: Option<[u8; 8]>,
    name: String,
    kind: SpanKind,
    start_unix_nanos: u64,
    attributes: Vec<(String, String)>,
    status: SpanStatus,
}

impl Span {
    pub fn start(
        name: impl Into<String>,
        kind: SpanKind,
        trace: &SpanContext,
        parent_span_id: Option<[u8; 8]>,
    ) -> Self {
        Self {
            enabled: trace.sampled && EXPORTER.get().is_some(),
            trace_id: trace.trace_id,
            span_id: trace.span_id,
            parent_span_id,
            name: name.into(),
            kind,
            start_unix_nanos: unix_nanos(),
            attributes: Vec::new(),
            status: SpanStatus::Unset,
        }
    }

    pub fn attribute(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes.push((key.into(), value.into()));
        self
    }

    pub fn set_attribute(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.attributes.push((key.into(), value.into()));
    }

    pub fn set_status(&mut self, status: SpanStatus) {
        self.status = status;
    }

    pub fn finish(self) {
        if !self.enabled {
            return;
        }
        let end_unix_nanos = unix_nanos();
        let data = SpanData {
            trace_id: self.trace_id,
            span_id: self.span_id,
            parent_span_id: self.parent_span_id,
            name: self.name,
            kind: self.kind,
            start_unix_nanos: self.start_unix_nanos,
            end_unix_nanos,
            attributes: self.attributes,
            status: self.status,
        };
        if let Some(handle) = EXPORTER.get() {
            let _ = handle.sender.send(data);
        }
    }
}

fn unix_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Which service is being traced.
#[derive(Clone, Debug)]
pub struct Options {
    pub service: String,
    pub version: String,
    pub env: String,
}

/// Holds the exporter worker until the service stops.
#[derive(Default)]
pub struct Shutdown {
    shutdown: Option<oneshot::Sender<()>>,
    done: Option<oneshot::Receiver<()>>,
}

impl Shutdown {
    /// Flushes the spans still waiting in the batch.
    pub async fn shutdown(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(done) = self.done.take()
            && tokio::time::timeout(Duration::from_secs(5), done)
                .await
                .is_err()
        {
            tracing::warn!("telemetry: OTLP flush timed out");
        }
    }
}

impl Drop for Shutdown {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}

struct ExporterHandle {
    sender: mpsc::UnboundedSender<SpanData>,
}

static EXPORTER: OnceLock<ExporterHandle> = OnceLock::new();

struct Exporter {
    client: reqwest::Client,
    endpoint: String,
    headers: Vec<(String, String)>,
    service: String,
    version: String,
    env: String,
}

impl Exporter {
    async fn export(&self, spans: &[SpanData]) {
        if spans.is_empty() {
            return;
        }
        let payload = export_payload(self, spans);
        let body = match serde_json::to_vec(&payload) {
            Ok(body) => body,
            Err(error) => {
                tracing::warn!(%error, "telemetry: encode OTLP spans");
                return;
            }
        };
        let mut request = self
            .client
            .post(&self.endpoint)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        for (key, value) in &self.headers {
            request = request.header(key.as_str(), value.as_str());
        }
        match request.send().await {
            Ok(response) if response.status().is_success() => {}
            Ok(response) => tracing::warn!(
                status = %response.status(),
                endpoint = %self.endpoint,
                "telemetry: OTLP export rejected"
            ),
            Err(error) => tracing::warn!(
                %error,
                endpoint = %self.endpoint,
                "telemetry: OTLP export failed"
            ),
        }
    }
}

fn string_attribute(key: &str, value: &str) -> serde_json::Value {
    serde_json::json!({
        "key": key,
        "value": {"stringValue": value},
    })
}

fn attributes_json(attributes: &[(String, String)]) -> Vec<serde_json::Value> {
    attributes
        .iter()
        .map(|(key, value)| string_attribute(key, value))
        .collect()
}

fn export_payload(exporter: &Exporter, spans: &[SpanData]) -> serde_json::Value {
    let spans: Vec<serde_json::Value> = spans
        .iter()
        .map(|span| {
            let mut object = serde_json::json!({
                "traceId": hex(&span.trace_id),
                "spanId": hex(&span.span_id),
                "name": span.name,
                "kind": span.kind.otlp(),
                "startTimeUnixNano": span.start_unix_nanos.to_string(),
                "endTimeUnixNano": span.end_unix_nanos.to_string(),
                "attributes": attributes_json(&span.attributes),
            });
            if let Some(parent) = span.parent_span_id {
                object["parentSpanId"] = serde_json::json!(hex(&parent));
            }
            match &span.status {
                SpanStatus::Unset => {}
                SpanStatus::Ok => {
                    object["status"] = serde_json::json!({"code": 1});
                }
                SpanStatus::Error(message) => {
                    object["status"] = serde_json::json!({"code": 2, "message": message});
                }
            }
            object
        })
        .collect();
    serde_json::json!({
        "resourceSpans": [{
            "resource": {
                "attributes": [
                    string_attribute("service.name", &exporter.service),
                    string_attribute("service.version", &exporter.version),
                    string_attribute("deployment.environment.name", &exporter.env),
                ],
            },
            "scopeSpans": [{
                "scope": {
                    "name": "micro-payments-rs",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "spans": spans,
            }],
        }],
    })
}

async fn run_exporter(
    mut receiver: mpsc::UnboundedReceiver<SpanData>,
    exporter: Exporter,
    mut shutdown: oneshot::Receiver<()>,
    done: oneshot::Sender<()>,
) {
    const MAX_BATCH: usize = 512;
    let mut batch: Vec<SpanData> = Vec::with_capacity(MAX_BATCH);
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;
    loop {
        tokio::select! {
            _ = &mut shutdown => {
                while let Ok(span) = receiver.try_recv() {
                    batch.push(span);
                    if batch.len() >= MAX_BATCH {
                        exporter.export(&batch).await;
                        batch.clear();
                    }
                }
                exporter.export(&batch).await;
                let _ = done.send(());
                return;
            }
            item = receiver.recv() => match item {
                Some(span) => {
                    batch.push(span);
                    if batch.len() >= MAX_BATCH {
                        exporter.export(&batch).await;
                        batch.clear();
                    }
                }
                None => {
                    exporter.export(&batch).await;
                    let _ = done.send(());
                    return;
                }
            },
            _ = ticker.tick() => {
                if !batch.is_empty() {
                    exporter.export(&batch).await;
                    batch.clear();
                }
            }
        }
    }
}

fn traces_endpoint() -> Option<String> {
    let raw = std::env::var("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })?;
    let raw = raw.trim().trim_end_matches('/');
    if raw.ends_with("/v1/traces") {
        Some(raw.to_owned())
    } else {
        Some(format!("{raw}/v1/traces"))
    }
}

fn otlp_headers() -> Vec<(String, String)> {
    let raw = std::env::var("OTEL_EXPORTER_OTLP_TRACES_HEADERS")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("OTEL_EXPORTER_OTLP_HEADERS")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_default();
    raw.split(',')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            let key = key.trim();
            let value = value.trim();
            (!key.is_empty() && !value.is_empty()).then(|| (key.to_owned(), value.to_owned()))
        })
        .collect()
}

fn otlp_timeout() -> Duration {
    let raw = std::env::var("OTEL_EXPORTER_OTLP_TRACES_TIMEOUT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("OTEL_EXPORTER_OTLP_TIMEOUT")
                .ok()
                .filter(|value| !value.trim().is_empty())
        });
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(10))
}

/// Sets up tracing. Trace context propagation is always enabled; when an OTLP
/// endpoint is configured, sampled spans are batched and exported over
/// OTLP/HTTP JSON.
pub fn setup(options: Options) -> Result<Shutdown, AppError> {
    let ratio = if options.env == "production" {
        0.1
    } else {
        1.0
    };
    set_sample_ratio(ratio);

    let Some(endpoint) = traces_endpoint() else {
        return Ok(Shutdown::default());
    };
    reqwest::Url::parse(&endpoint)
        .map_err(|error| AppError::internal(error).context("telemetry: OTLP endpoint"))?;
    let client = reqwest::Client::builder()
        .timeout(otlp_timeout())
        .build()
        .map_err(|error| AppError::internal(error).context("telemetry: OTLP client"))?;
    let exporter = Exporter {
        client,
        endpoint: endpoint.clone(),
        headers: otlp_headers(),
        service: options.service.clone(),
        version: options.version.clone(),
        env: options.env.clone(),
    };
    let (sender, receiver) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let (done_tx, done_rx) = oneshot::channel();
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(run_exporter(receiver, exporter, shutdown_rx, done_tx));
        }
        Err(_) => {
            std::thread::Builder::new()
                .name("otlp-exporter".to_owned())
                .spawn(move || {
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => {
                            runtime.block_on(run_exporter(receiver, exporter, shutdown_rx, done_tx))
                        }
                        Err(error) => {
                            tracing::warn!(%error, "telemetry: start OTLP exporter runtime");
                        }
                    }
                })
                .map_err(|error| AppError::internal(error).context("telemetry: exporter thread"))?;
        }
    }
    let _ = EXPORTER.set(ExporterHandle { sender });
    tracing::info!(
        service = %options.service,
        endpoint = %endpoint,
        "OTLP trace exporter enabled"
    );
    Ok(Shutdown {
        shutdown: Some(shutdown_tx),
        done: Some(done_rx),
    })
}
