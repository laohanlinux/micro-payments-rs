//! Liveness and readiness probes for every service.

use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{Router, extract::State, http::StatusCode, response::Response, routing::get};
use serde_json::json;

use crate::platform::http::json_response;

/// Reports whether something the service needs is reachable.
pub type Check =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + Sync>;

/// Answers `/healthz` and `/readyz`.
#[derive(Clone)]
pub struct Probes {
    checks: Arc<BTreeMap<String, Check>>,
    draining: Arc<AtomicBool>,
}

impl Probes {
    pub fn new(checks: BTreeMap<String, Check>) -> Self {
        Self {
            checks: Arc::new(checks),
            draining: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn router(self) -> Router {
        Router::new()
            .route("/healthz", get(live))
            .route("/readyz", get(ready))
            .with_state(self)
    }

    /// Makes readiness fail, and then waits for `delay`: long enough for load
    /// balancers to notice before the server stops accepting connections.
    pub async fn drain(&self, delay: Duration) {
        self.draining.store(true, Ordering::SeqCst);
        if !delay.is_zero() {
            tracing::info!(?delay, "draining: readiness fails from now on");
            tokio::time::sleep(delay).await;
        }
    }
}

async fn live() -> Response {
    json_response(StatusCode::OK, &json!({ "status": "ok" }))
}

async fn ready(State(probes): State<Probes>) -> Response {
    if probes.draining.load(Ordering::SeqCst) {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({ "status": "draining" }),
        );
    }
    let mut failed = Vec::new();
    for (name, check) in probes.checks.iter() {
        let passed = match tokio::time::timeout(Duration::from_secs(2), (check)()).await {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                tracing::warn!(check = %name, %error, "not ready");
                false
            }
            Err(_) => {
                tracing::warn!(check = %name, "not ready: timed out");
                false
            }
        };
        if !passed {
            failed.push(name.clone());
        }
    }
    if !failed.is_empty() {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({ "status": "unavailable", "failed": failed }),
        );
    }
    json_response(StatusCode::OK, &json!({ "status": "ready" }))
}

/// Asks the service listening on `addr`, like `:8081`, whether it's ready.
pub async fn probe(addr: &str) -> Result<(), String> {
    let port = addr
        .rsplit_once(':')
        .map(|(_, port)| port)
        .ok_or_else(|| format!("healthcheck: invalid address {addr}"))?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .no_proxy()
        .build()
        .map_err(|error| format!("healthcheck: {error}"))?;
    let response = client
        .get(format!("http://127.0.0.1:{port}/readyz"))
        .send()
        .await
        .map_err(|error| format!("healthcheck: {error}"))?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("healthcheck: {}", response.status()));
    }
    Ok(())
}

/// A readiness check that runs `SELECT 1` on a pool.
pub fn postgres_check(pool: sqlx::PgPool) -> Check {
    Arc::new(move || {
        let pool = pool.clone();
        Box::pin(async move {
            sqlx::query("SELECT 1")
                .execute(&pool)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        })
    })
}
