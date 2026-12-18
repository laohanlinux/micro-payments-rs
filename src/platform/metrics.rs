//! Minimal Prometheus metrics: counters, histograms, and gauges read at
//! scrape time, exposed as Prometheus text on `/metrics`.

use std::{
    collections::HashMap,
    fmt::Write as _,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, OnceLock},
};

use axum::{
    Router,
    extract::{MatchedPath, Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
};

use crate::platform::http::json_response;

type LabelSet = Vec<(String, String)>;
type AsyncGauge = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = f64> + Send>> + Send + Sync>;

#[derive(Default)]
struct CounterValue {
    value: f64,
}

#[derive(Clone)]
pub struct Counter {
    inner: Arc<Mutex<CounterValue>>,
}

impl Counter {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(CounterValue::default())),
        }
    }

    pub fn inc(&self) {
        self.add(1.0);
    }

    pub fn add(&self, delta: f64) {
        let mut value = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        value.value += delta;
    }

    fn value(&self) -> f64 {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).value
    }
}

pub struct CounterVec {
    name: String,
    help: String,
    labels: Vec<String>,
    entries: Mutex<Vec<(LabelSet, Arc<Counter>)>>,
}

impl CounterVec {
    fn new(name: &str, help: &str, labels: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            help: help.to_owned(),
            labels: labels.iter().map(|label| (*label).to_owned()).collect(),
            entries: Mutex::new(Vec::new()),
        }
    }

    fn labels_for(&self, values: &[&str]) -> LabelSet {
        self.labels
            .iter()
            .zip(values.iter())
            .map(|(name, value)| (name.clone(), (*value).to_owned()))
            .collect()
    }

    fn counter(&self, values: &[&str]) -> Arc<Counter> {
        let labels = self.labels_for(values);
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, counter)) = entries.iter().find(|(key, _)| key == &labels) {
            return counter.clone();
        }
        let counter = Arc::new(Counter::new());
        entries.push((labels, counter.clone()));
        counter
    }

    pub fn inc(&self, values: &[&str]) {
        self.counter(values).inc();
    }

    pub fn add(&self, values: &[&str], delta: f64) {
        self.counter(values).add(delta);
    }

    /// Creates the series at zero, so `increase()` sees its first value.
    pub fn ensure(&self, values: &[&str]) {
        let _ = self.counter(values);
    }

    fn render(&self) -> String {
        let mut out = header(&self.name, &self.help, "counter");
        let mut entries: Vec<(LabelSet, Arc<Counter>)> = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(labels, counter)| (labels.clone(), counter.clone()))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (labels, counter) in entries {
            let _ = writeln!(
                out,
                "{}{} {}",
                self.name,
                format_labels(&labels, None),
                number(counter.value())
            );
        }
        out
    }
}

/// A gauge whose value the process sets directly.
pub struct Gauge {
    name: String,
    help: String,
    value: Mutex<f64>,
}

impl Gauge {
    fn new(name: &str, help: &str) -> Self {
        Self {
            name: name.to_owned(),
            help: help.to_owned(),
            value: Mutex::new(0.0),
        }
    }

    pub fn set(&self, value: f64) {
        *self.value.lock().unwrap_or_else(|e| e.into_inner()) = value;
    }

    fn value(&self) -> f64 {
        *self.value.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn render(&self) -> String {
        let mut out = header(&self.name, &self.help, "gauge");
        let _ = writeln!(out, "{} {}", self.name, number(self.value()));
        out
    }
}

struct HistogramValue {
    buckets: Vec<u64>,
    sum: f64,
    count: u64,
}

#[derive(Clone)]
pub struct Histogram {
    buckets: Vec<f64>,
    inner: Arc<Mutex<HistogramValue>>,
}

impl Histogram {
    fn new(buckets: &[f64]) -> Self {
        Self {
            buckets: buckets.to_vec(),
            inner: Arc::new(Mutex::new(HistogramValue {
                buckets: vec![0; buckets.len()],
                sum: 0.0,
                count: 0,
            })),
        }
    }

    pub fn observe(&self, value: f64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for (index, bound) in self.buckets.iter().enumerate() {
            if value <= *bound {
                inner.buckets[index] += 1;
                break;
            }
        }
        inner.sum += value;
        inner.count += 1;
    }
}

pub struct HistogramVec {
    name: String,
    help: String,
    labels: Vec<String>,
    buckets: Vec<f64>,
    entries: Mutex<Vec<(LabelSet, Histogram)>>,
}

impl HistogramVec {
    fn new(name: &str, help: &str, buckets: &[f64], labels: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            help: help.to_owned(),
            labels: labels.iter().map(|label| (*label).to_owned()).collect(),
            buckets: buckets.to_vec(),
            entries: Mutex::new(Vec::new()),
        }
    }

    fn histogram(&self, values: &[&str]) -> Histogram {
        let labels: LabelSet = self
            .labels
            .iter()
            .zip(values.iter())
            .map(|(name, value)| (name.clone(), (*value).to_owned()))
            .collect();
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, histogram)) = entries.iter().find(|(key, _)| key == &labels) {
            return histogram.clone();
        }
        let histogram = Histogram::new(&self.buckets);
        entries.push((labels, histogram.clone()));
        histogram
    }

    pub fn observe(&self, values: &[&str], value: f64) {
        self.histogram(values).observe(value);
    }

    fn render(&self) -> String {
        let mut out = header(&self.name, &self.help, "histogram");
        let mut entries: Vec<(LabelSet, Histogram)> = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(labels, histogram)| (labels.clone(), histogram.clone()))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (labels, histogram) in entries {
            let inner = histogram.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut cumulative = 0_u64;
            for (index, bound) in histogram.buckets.iter().enumerate() {
                cumulative += inner.buckets[index];
                let _ = writeln!(
                    out,
                    "{}_bucket{} {}",
                    self.name,
                    format_labels(&labels, Some(&bound.to_string())),
                    cumulative
                );
            }
            let _ = writeln!(
                out,
                "{}_bucket{} {}",
                self.name,
                format_labels(&labels, Some("+Inf")),
                inner.count
            );
            let _ = writeln!(
                out,
                "{}_sum{} {}",
                self.name,
                format_labels(&labels, None),
                number(inner.sum)
            );
            let _ = writeln!(
                out,
                "{}_count{} {}",
                self.name,
                format_labels(&labels, None),
                inner.count
            );
        }
        out
    }
}

struct GaugeFunc {
    name: String,
    help: String,
    kind: &'static str,
    labels: LabelSet,
    value: AsyncGauge,
}

enum Family {
    CounterVec(Arc<CounterVec>),
    HistogramVec(Arc<HistogramVec>),
    Gauge(Arc<Gauge>),
    GaugeFunc(Arc<GaugeFunc>),
}

impl Family {
    fn name(&self) -> &str {
        match self {
            Self::CounterVec(metric) => &metric.name,
            Self::HistogramVec(metric) => &metric.name,
            Self::Gauge(metric) => &metric.name,
            Self::GaugeFunc(metric) => &metric.name,
        }
    }

    async fn render(&self) -> String {
        match self {
            Self::CounterVec(metric) => metric.render(),
            Self::HistogramVec(metric) => metric.render(),
            Self::Gauge(metric) => metric.render(),
            Self::GaugeFunc(metric) => {
                let value = (metric.value)().await;
                let mut out = header(&metric.name, &metric.help, metric.kind);
                let _ = writeln!(
                    out,
                    "{}{} {}",
                    metric.name,
                    format_labels(&metric.labels, None),
                    number(value)
                );
                out
            }
        }
    }
}

#[derive(Default)]
struct Registry {
    families: Mutex<Vec<Family>>,
}

impl Registry {
    fn register(&self, family: Family) {
        let name = family.name().to_owned();
        let mut families = self.families.lock().unwrap_or_else(|e| e.into_inner());
        families.retain(|existing| existing.name() != name);
        families.push(family);
    }

    async fn render(&self) -> String {
        let families: Vec<Arc<Family>> = self
            .families
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|family| match family {
                Family::CounterVec(metric) => Arc::new(Family::CounterVec(metric.clone())),
                Family::HistogramVec(metric) => Arc::new(Family::HistogramVec(metric.clone())),
                Family::Gauge(metric) => Arc::new(Family::Gauge(metric.clone())),
                Family::GaugeFunc(metric) => Arc::new(Family::GaugeFunc(metric.clone())),
            })
            .collect();
        let mut out = String::new();
        for family in families {
            out.push_str(&family.render().await);
        }
        out
    }
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Registry::default)
}

pub fn counter_vec(name: &str, help: &str, labels: &[&str]) -> Arc<CounterVec> {
    let metric = Arc::new(CounterVec::new(name, help, labels));
    registry().register(Family::CounterVec(metric.clone()));
    metric
}

pub fn histogram_vec(
    name: &str,
    help: &str,
    buckets: &[f64],
    labels: &[&str],
) -> Arc<HistogramVec> {
    let metric = Arc::new(HistogramVec::new(name, help, buckets, labels));
    registry().register(Family::HistogramVec(metric.clone()));
    metric
}

pub fn gauge(name: &str, help: &str) -> Arc<Gauge> {
    let metric = Arc::new(Gauge::new(name, help));
    registry().register(Family::Gauge(metric.clone()));
    metric
}

pub fn gauge_func<F>(name: &str, help: &str, labels: &[(&str, &str)], value: F)
where
    F: Fn() -> f64 + Send + Sync + 'static,
{
    gauge_func_async(name, help, labels, move || {
        let value = value();
        Box::pin(async move { value })
    });
}

pub fn gauge_func_async<F>(name: &str, help: &str, labels: &[(&str, &str)], value: F)
where
    F: Fn() -> Pin<Box<dyn Future<Output = f64> + Send>> + Send + Sync + 'static,
{
    function_metric(name, help, "gauge", labels, value);
}

/// A counter whose value is read when scraped, like Go's `prometheus.CounterFunc`.
pub fn counter_func<F>(name: &str, help: &str, labels: &[(&str, &str)], value: F)
where
    F: Fn() -> f64 + Send + Sync + 'static,
{
    function_metric(name, help, "counter", labels, move || {
        let value = value();
        Box::pin(async move { value })
    });
}

fn function_metric<F>(name: &str, help: &str, kind: &'static str, labels: &[(&str, &str)], value: F)
where
    F: Fn() -> Pin<Box<dyn Future<Output = f64> + Send>> + Send + Sync + 'static,
{
    registry().register(Family::GaugeFunc(Arc::new(GaugeFunc {
        name: name.to_owned(),
        help: help.to_owned(),
        kind,
        labels: labels
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        value: Arc::new(value),
    })));
}

/// Renders every registered metric in Prometheus text format.
pub async fn render() -> String {
    registry().render().await
}

/// The `/metrics` endpoint.
pub fn router() -> Router {
    Router::new().route("/metrics", get(metrics)).with_state(())
}

async fn metrics(State(()): State<()>) -> Response {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        render().await,
    )
        .into_response()
}

fn request_duration() -> &'static Arc<HistogramVec> {
    static DURATION: OnceLock<Arc<HistogramVec>> = OnceLock::new();
    DURATION.get_or_init(|| {
        histogram_vec(
            "http_request_duration_seconds",
            "How long HTTP requests took, by method, route and status code.",
            &[
                0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
            ],
            &["method", "route", "code"],
        )
    })
}

fn quiet(path: &str) -> bool {
    matches!(path, "/healthz" | "/readyz" | "/metrics")
}

/// Records `http_request_duration_seconds` for every non-quiet request.
pub async fn middleware(request: Request, next: Next) -> Response {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    if quiet(&path) {
        return next.run(request).await;
    }
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_else(|| "unmatched".to_owned());
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    let code = response.status().as_u16().to_string();
    request_duration().observe(&[&method, &route, &code], started.elapsed().as_secs_f64());
    response
}

/// Adds the metrics middleware to a router.
pub fn instrument(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(middleware))
}

/// Reports pool size and in-use connections at each scrape.
pub fn register_postgres_metrics(name: &str, pool: sqlx::PgPool) {
    let max = pool.options().get_max_connections() as f64;
    gauge_func(
        "db_pool_max_conns",
        "The most connections the pool may open.",
        &[("pool", name)],
        move || max,
    );
    let acquired_pool = pool.clone();
    gauge_func_async(
        "db_pool_acquired_conns",
        "Connections in use right now.",
        &[("pool", name)],
        move || {
            let pool = acquired_pool.clone();
            Box::pin(async move {
                let stats = pool.stats();
                (stats.size as usize).saturating_sub(stats.num_idle) as f64
            })
        },
    );
    let acquires_pool = pool.clone();
    counter_func(
        "db_pool_acquires_total",
        "Connections handed out.",
        &[("pool", name)],
        move || acquires_pool.stats().acquires as f64,
    );
    let waits_pool = pool.clone();
    counter_func(
        "db_pool_waits_total",
        "Acquires that waited: every connection was busy.",
        &[("pool", name)],
        move || waits_pool.stats().waits as f64,
    );
    let wait_time_pool = pool;
    counter_func(
        "db_pool_wait_seconds_total",
        "Time spent waiting for a connection.",
        &[("pool", name)],
        move || wait_time_pool.stats().wait_time.as_secs_f64(),
    );
}

/// Reports the outbox backlog and the age of its oldest unpublished event.
pub fn register_outbox_metrics(pool: sqlx::PgPool) {
    let pending_pool = pool.clone();
    gauge_func_async(
        "outbox_pending_events",
        "Events written to the outbox, and not published yet.",
        &[],
        move || {
            let pool = pending_pool.clone();
            Box::pin(async move {
                let result = tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    sqlx::query_scalar::<_, f64>(
                        "SELECT count(*)::float8 FROM outbox WHERE published_at IS NULL",
                    )
                    .fetch_one(&pool),
                )
                .await;
                match result {
                    Ok(Ok(value)) => value,
                    _ => f64::NAN,
                }
            })
        },
    );
    gauge_func_async(
        "outbox_lag_seconds",
        "How long the oldest unpublished event has waited.",
        &[],
        move || {
            let pool = pool.clone();
            Box::pin(async move {
                let result = tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    sqlx::query_scalar::<_, f64>(
                        "SELECT coalesce(extract(epoch FROM now() - min(created_at)), 0)::float8
                         FROM outbox WHERE published_at IS NULL",
                    )
                    .fetch_one(&pool),
                )
                .await;
                match result {
                    Ok(Ok(value)) => value,
                    _ => f64::NAN,
                }
            })
        },
    );
}

/// Reports what the last successful reconciliation found.
pub fn register_reconcile_metrics(pool: sqlx::PgPool) {
    gauge_func_async(
        "reconciliation_discrepancies",
        "What the last reconciliation found. Anything but 0 needs a person.",
        &[],
        move || {
            let pool = pool.clone();
            Box::pin(async move {
                let result = tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    sqlx::query_scalar::<_, f64>(
                        "SELECT jsonb_array_length(summary->'discrepancies')::float8
                         FROM job_runs WHERE job = 'reconcile' AND status = 'succeeded'
                         ORDER BY slot DESC LIMIT 1",
                    )
                    .fetch_one(&pool),
                )
                .await;
                match result {
                    Ok(Ok(value)) => value,
                    _ => f64::NAN,
                }
            })
        },
    );
}

fn header(name: &str, help: &str, kind: &str) -> String {
    format!("# HELP {name} {help}\n# TYPE {name} {kind}\n")
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('"', "\\\"")
}

fn format_labels(labels: &LabelSet, extra: Option<&str>) -> String {
    let mut all: Vec<(String, String)> = labels.to_vec();
    if let Some(le) = extra {
        all.push(("le".to_owned(), le.to_owned()));
    }
    if all.is_empty() {
        return String::new();
    }
    let body = all
        .iter()
        .map(|(name, value)| format!("{name}=\"{}\"", escape(value)))
        .collect::<Vec<_>>()
        .join(",");
    format!("{{{body}}}")
}

fn number(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_owned()
    } else if value.is_infinite() {
        if value.is_sign_positive() {
            "+Inf".to_owned()
        } else {
            "-Inf".to_owned()
        }
    } else {
        format!("{value}")
    }
}

#[allow(dead_code)]
fn _assert_response(_: Response) {
    let _ = json_response(StatusCode::OK, &());
}

#[allow(dead_code)]
fn _assert_hash_map() {
    let _: HashMap<String, String> = HashMap::new();
}
