//! Scheduled jobs and leader election, so a job runs on exactly one replica.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{Connection as _, PgConnection, PgPool};
use tokio::sync::watch;
use tokio::task::JoinSet;

use payments_shared::platform::{
    errors::AppError,
    metrics::{self, CounterVec, Gauge},
};

fn job_runs_metric() -> &'static Arc<CounterVec> {
    static RUNS: std::sync::OnceLock<Arc<CounterVec>> = std::sync::OnceLock::new();
    RUNS.get_or_init(|| {
        metrics::counter_vec(
            "job_runs_total",
            "Runs of scheduled jobs, by job, and whether they succeeded.",
            &["job", "status"],
        )
    })
}

fn leading_metric() -> &'static Arc<Gauge> {
    static LEADING: std::sync::OnceLock<Arc<Gauge>> = std::sync::OnceLock::new();
    LEADING.get_or_init(|| {
        metrics::gauge(
            "jobs_leader",
            "1 while this replica leads, and runs the jobs. Summed over replicas: 1.",
        )
    })
}

pub type JobRun =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<Value, AppError>> + Send>> + Send + Sync>;

/// Work that runs on a schedule.
#[derive(Clone)]
pub struct Job {
    pub name: String,
    /// How often: 24 hours is once a day.
    pub every: Duration,
    /// How far into each period: with a day, 2 hours is 02:00 UTC.
    pub at: Duration,
    pub run: JobRun,
}

impl Job {
    /// When `job` is next due after `t`: `at` past a multiple of `every`,
    /// counted from midnight UTC. Every replica works out the same times.
    pub fn next(&self, t: DateTime<Utc>) -> DateTime<Utc> {
        let every_ns = i128::try_from(self.every.as_nanos()).unwrap_or(i128::MAX);
        let at_ns = i128::try_from(self.at.as_nanos()).unwrap_or(0);
        let t_ns = t.timestamp_nanos_opt().unwrap_or(0) as i128;
        let shifted = t_ns - at_ns;
        let truncated = shifted.div_euclid(every_ns) * every_ns;
        let next_ns = truncated + every_ns + at_ns;
        let seconds = i64::try_from(next_ns.div_euclid(1_000_000_000)).unwrap_or(0);
        let nanos = u32::try_from(next_ns.rem_euclid(1_000_000_000)).unwrap_or(0);
        DateTime::from_timestamp(seconds, nanos).unwrap_or(t)
    }
}

/// Runs jobs when they're due, and keeps their history in `job_runs`.
pub struct Runner {
    pool: PgPool,
    jobs: Vec<Job>,
}

impl Runner {
    pub fn new(pool: PgPool, jobs: Vec<Job>) -> Self {
        Self { pool, jobs }
    }

    /// Runs each job whenever it's due, until `shutdown` completes. Only the
    /// leader calls it.
    pub async fn run_until<F: Future<Output = ()>>(&self, shutdown: F) {
        tokio::pin!(shutdown);
        let mut tasks = JoinSet::new();
        for job in &self.jobs {
            let pool = self.pool.clone();
            let job = job.clone();
            tasks.spawn(async move {
                loop {
                    let slot = job.next(Utc::now());
                    let wait = slot
                        .signed_duration_since(Utc::now())
                        .to_std()
                        .unwrap_or(Duration::ZERO);
                    tokio::time::sleep(wait).await;
                    run_once(&pool, &job, slot).await;
                }
            });
        }
        tokio::select! {
            _ = &mut shutdown => {}
            _ = tasks.join_next() => {}
        }
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }

    pub async fn run(&self) {
        self.run_until(std::future::pending()).await;
    }
}

async fn run_once(pool: &PgPool, job: &Job, slot: DateTime<Utc>) {
    let claimed: Option<i64> = sqlx::query_scalar(
        "INSERT INTO job_runs (job, slot) VALUES ($1, $2)
         ON CONFLICT (job, slot) DO NOTHING RETURNING id",
    )
    .bind(&job.name)
    .bind(slot)
    .fetch_optional(pool)
    .await
    .unwrap_or_else(|error| {
        tracing::error!(job = %job.name, %error, "claim a job run");
        None
    });
    let Some(id) = claimed else {
        return;
    };
    let deadline = job.every;
    let started = std::time::Instant::now();
    let outcome = tokio::time::timeout(deadline, (job.run)()).await;
    let (status, summary) = match outcome {
        Ok(Ok(summary)) => ("succeeded", summary),
        Ok(Err(error)) => ("failed", json!({ "error": error.to_string() })),
        Err(_) => ("failed", json!({ "error": "job timed out" })),
    };
    job_runs_metric().inc(&[&job.name, status]);
    if status == "failed" {
        tracing::error!(job = %job.name, took_ms = started.elapsed().as_millis() as u64, summary = %summary, "job failed");
    } else {
        tracing::info!(job = %job.name, took_ms = started.elapsed().as_millis() as u64, "job succeeded");
    }
    if let Err(error) = sqlx::query(
        "UPDATE job_runs SET status = $2, summary = $3, finished_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(summary)
    .execute(pool)
    .await
    {
        tracing::error!(job = %job.name, %error, "record a job run");
    }
}

/// Picks one leader among a service's replicas with a Postgres advisory lock.
pub struct Elector {
    pub dsn: String,
    /// Replicas that use the same name compete.
    pub lock: String,
    /// How often the leader checks its session.
    pub retry: Duration,
}

impl Elector {
    pub fn new(dsn: impl Into<String>, lock: impl Into<String>) -> Self {
        Self {
            dsn: dsn.into(),
            lock: lock.into(),
            retry: Duration::from_secs(5),
        }
    }

    /// Calls `lead` whenever this replica becomes the leader, with a stop
    /// channel that is closed when it stops being one. Runs until `shutdown`
    /// changes to true.
    pub async fn run_until<F>(&self, lead: F, mut shutdown: watch::Receiver<bool>)
    where
        F: Fn(watch::Receiver<bool>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync,
    {
        loop {
            if *shutdown.borrow() {
                return;
            }
            if let Err(error) = self.campaign(&lead, &mut shutdown).await {
                tracing::warn!(lock = %self.lock, %error, "leader election");
            }
            if *shutdown.borrow() {
                return;
            }
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return;
                    }
                }
                _ = tokio::time::sleep(self.retry) => {}
            }
        }
    }

    async fn campaign<F>(
        &self,
        lead: &F,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<(), AppError>
    where
        F: Fn(watch::Receiver<bool>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync,
    {
        let mut connection = PgConnection::connect(&self.dsn)
            .await
            .map_err(|error| AppError::internal(error).context("leader election: connect"))?;
        tracing::info!(lock = %self.lock, "waiting to lead");
        let locked = tokio::select! {
            _ = shutdown.changed() => return Ok(()),
            result = sqlx::query("SELECT pg_advisory_lock(hashtext($1))")
                .bind(&self.lock)
                .execute(&mut connection) => result,
        };
        locked.map_err(|error| AppError::internal(error).context("leader election: lock"))?;
        tracing::info!(lock = %self.lock, "leading");
        leading_metric().set(1.0);
        let (stop, stop_rx) = watch::channel(false);
        let mut lead_task = tokio::spawn(lead(stop_rx));
        let mut lead_finished = false;
        let lost = loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break None;
                    }
                }
                result = &mut lead_task => {
                    lead_finished = true;
                    break Some(AppError::internal(std::io::Error::other(match result {
                        Ok(()) => "job runner exited".to_owned(),
                        Err(error) => format!("job runner failed: {error}"),
                    })));
                }
                _ = tokio::time::sleep(self.retry) => {}
            }
            let alive =
                tokio::time::timeout(self.retry, sqlx::query("SELECT 1").execute(&mut connection))
                    .await;
            if !matches!(alive, Ok(Ok(_))) {
                break Some(AppError::internal(std::io::Error::other(
                    "lost the session, and the lock",
                )));
            }
        };
        let _ = stop.send(true);
        if !lead_finished {
            let _ = lead_task.await;
        }
        leading_metric().set(0.0);
        let _ = connection.close().await;
        lost.map_or(Ok(()), Err)
    }
}
