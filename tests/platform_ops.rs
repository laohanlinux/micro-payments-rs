//! Health probes, the outbox relay, scheduled jobs, and leader election.

use std::{
    collections::BTreeMap,
    str::FromStr as _,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::Response,
};
use chrono::{TimeZone as _, Utc};
use http_body_util::BodyExt as _;
use micro_payments_rs::{
    db::{
        migrations,
        wallet::{InsertOutboxEventParams, insert_outbox_event},
    },
    platform::{
        health::{self, Check, Probes},
        jobs::{Elector, Job, Runner},
        metrics, nats,
        outbox::Relay,
    },
};
use serde_json::{Value, json};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::sync::watch;
use tower::ServiceExt as _;
use uuid::Uuid;

const ADMIN_SETUP_LOCK: i64 = 0x6d69_6372_6f5f_7464;

async fn read_body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn request(uri: &str) -> Request<Body> {
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

fn ok_check() -> Check {
    Arc::new(|| {
        Box::pin(async { Ok(()) })
            as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>
    })
}

fn failing_check() -> Check {
    Arc::new(|| {
        Box::pin(async { Err("connection refused".to_owned()) })
            as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>
    })
}

#[tokio::test]
async fn health_probes_report_readiness_and_draining() {
    let healthy = Probes::new(BTreeMap::from([("postgres".to_owned(), ok_check())]));
    let router = healthy.clone().router();

    let live = router.clone().oneshot(request("/healthz")).await.unwrap();
    assert_eq!(live.status(), StatusCode::OK);
    assert_eq!(read_body(live).await, json!({"status": "ok"}));

    let ready = router.clone().oneshot(request("/readyz")).await.unwrap();
    assert_eq!(ready.status(), StatusCode::OK);
    assert_eq!(read_body(ready).await, json!({"status": "ready"}));

    healthy.drain(Duration::ZERO).await;
    let draining = router.clone().oneshot(request("/readyz")).await.unwrap();
    assert_eq!(draining.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(read_body(draining).await, json!({"status": "draining"}));

    let failing = Probes::new(BTreeMap::from([
        ("postgres".to_owned(), failing_check()),
        ("nats".to_owned(), ok_check()),
    ]));
    let unavailable = failing
        .clone()
        .router()
        .oneshot(request("/readyz"))
        .await
        .unwrap();
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        read_body(unavailable).await,
        json!({"status": "unavailable", "failed": ["postgres"]})
    );

    // The probe helper talks to a real listener.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_probes = healthy.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, server_probes.router()).await.unwrap();
    });
    // Draining fails the probe.
    assert!(health::probe(&addr.to_string()).await.is_err());
    let fresh = Probes::new(BTreeMap::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server2 = tokio::spawn(async move {
        axum::serve(listener, fresh.router()).await.unwrap();
    });
    health::probe(&addr.to_string()).await.unwrap();
    server.abort();
    server2.abort();
}

#[test]
fn jobs_compute_their_next_utc_slot() {
    let job = Job {
        name: "reconcile".to_owned(),
        every: Duration::from_secs(24 * 60 * 60),
        at: Duration::from_secs(2 * 60 * 60),
        run: Arc::new(|| Box::pin(async { Ok(json!({})) })),
    };
    let before = Utc.with_ymd_and_hms(2026, 12, 17, 1, 0, 0).unwrap();
    let due = Utc.with_ymd_and_hms(2026, 12, 17, 2, 0, 0).unwrap();
    let after = Utc.with_ymd_and_hms(2026, 12, 17, 3, 0, 0).unwrap();
    let tomorrow = Utc.with_ymd_and_hms(2026, 12, 18, 2, 0, 0).unwrap();
    assert_eq!(job.next(before), due);
    assert_eq!(job.next(due), tomorrow);
    assert_eq!(job.next(after), tomorrow);

    let hourly = Job {
        every: Duration::from_secs(60 * 60),
        at: Duration::from_secs(30 * 60),
        ..job
    };
    let t = Utc.with_ymd_and_hms(2026, 12, 17, 3, 45, 0).unwrap();
    assert_eq!(
        hourly.next(t),
        Utc.with_ymd_and_hms(2026, 12, 17, 4, 30, 0).unwrap()
    );
}

struct TestSchema {
    pool: PgPool,
    admin: PgPool,
    name: String,
}

impl TestSchema {
    async fn new(prefix: &str) -> Option<Self> {
        let url = std::env::var("MICRO_PAYMENTS_TEST_DATABASE_URL").ok()?;
        let admin = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .unwrap_or_else(|error| panic!("connect to the test database: {error}"));
        let mut connection = admin.acquire().await.expect("acquire an admin connection");
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(ADMIN_SETUP_LOCK)
            .execute(&mut *connection)
            .await
            .expect("lock shared setup");
        sqlx::raw_sql(
            r#"
            DO $$
            BEGIN
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'wallet_app') THEN
                    CREATE ROLE wallet_app;
                END IF;
            END
            $$;
            "#,
        )
        .execute(&mut *connection)
        .await
        .expect("install wallet_app role");
        sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(ADMIN_SETUP_LOCK)
            .execute(&mut *connection)
            .await
            .expect("unlock shared setup");
        drop(connection);

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let name = format!(
            "micro_payments_ops_{prefix}_{}_{}",
            std::process::id(),
            nanos
        );
        let create = format!(r#"CREATE SCHEMA "{name}""#);
        sqlx::query(&create)
            .execute(&admin)
            .await
            .unwrap_or_else(|error| panic!("create schema {name}: {error}"));
        let options = PgConnectOptions::from_str(&url)
            .expect("the test database URL parses")
            .options([("search_path", format!("{name},public"))]);
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .unwrap_or_else(|error| panic!("connect with schema {name}: {error}"));
        migrations::run(&pool, migrations::WALLET)
            .await
            .expect("apply wallet migrations");
        Some(Self { pool, admin, name })
    }

    async fn cleanup(self) {
        self.pool.close().await;
        let drop = format!(r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#, self.name);
        let _ = sqlx::query(&drop).execute(&self.admin).await;
        self.admin.close().await;
    }
}

#[tokio::test]
async fn outbox_relay_publishes_marks_published_and_cleans_up() {
    let Some(database) = TestSchema::new("outbox").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let Some(nats_url) = std::env::var("MICRO_PAYMENTS_TEST_NATS_URL").ok() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_NATS_URL is not set");
        database.cleanup().await;
        return;
    };
    let client = nats::connect(&nats_url, "outbox-test").await.unwrap();
    let jetstream = async_nats::jetstream::new(client);
    let subject = format!("outbox.test.{}", Uuid::new_v4().simple());
    let stream_name = format!("OUTBOX_{}", Uuid::new_v4().simple());
    nats::ensure_stream(
        &jetstream,
        async_nats::jetstream::stream::Config {
            name: stream_name.clone(),
            subjects: vec![subject.clone()],
            storage: async_nats::jetstream::stream::StorageType::Memory,
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let event_id = Uuid::new_v4();
    insert_outbox_event(
        &database.pool,
        InsertOutboxEventParams {
            event_id,
            subject: subject.clone(),
            payload: json!({"id": event_id, "type": "test.v1"}).to_string(),
            trace_context: json!({}),
        },
    )
    .await
    .unwrap();

    let mut relay = Relay::new(database.pool.clone(), jetstream.clone());
    relay.batch_size = 10;
    relay.retention = Duration::from_secs(60);
    assert_eq!(relay.publish_batch().await.unwrap(), 1);
    assert_eq!(relay.publish_batch().await.unwrap(), 0);

    let published: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT published_at FROM outbox WHERE event_id = $1")
            .bind(event_id)
            .fetch_one(&database.pool)
            .await
            .unwrap();
    assert!(published.is_some());

    let mut stream = jetstream.get_stream(&stream_name).await.unwrap();
    assert_eq!(stream.info().await.unwrap().state.messages, 1);

    sqlx::query("UPDATE outbox SET published_at = now() - interval '2 hours' WHERE event_id = $1")
        .bind(event_id)
        .execute(&database.pool)
        .await
        .unwrap();
    assert_eq!(relay.cleanup().await.unwrap(), 1);

    database.cleanup().await;
}

#[tokio::test]
async fn runner_records_a_succeeded_job_run() {
    let Some(database) = TestSchema::new("runner").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let runs = Arc::new(AtomicUsize::new(0));
    let counter = runs.clone();
    let job = Job {
        name: "test-job".to_owned(),
        every: Duration::from_millis(80),
        at: Duration::ZERO,
        run: Arc::new(move || {
            let counter = counter.clone();
            Box::pin(async move {
                let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(json!({"runs": n}))
            })
        }),
    };
    let runner = Runner::new(database.pool.clone(), vec![job]);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        runner
            .run_until(async move {
                let _ = stop_rx.await;
            })
            .await;
    });

    let mut row: Option<(String, Value)> = None;
    for _ in 0..100 {
        row = sqlx::query_as(
            "SELECT status, summary FROM job_runs WHERE job = 'test-job' AND status = 'succeeded' ORDER BY id LIMIT 1",
        )
        .fetch_optional(&database.pool)
        .await
        .unwrap();
        if row.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, summary) = row.expect("the job ran");
    assert_eq!(status, "succeeded");
    assert!(summary["runs"].as_u64().unwrap() >= 1);
    let _ = stop_tx.send(());
    task.await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn elector_keeps_one_leader_and_hands_over() {
    let Some(dsn) = std::env::var("MICRO_PAYMENTS_TEST_DATABASE_URL").ok() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let lock = format!("test-jobs-{}", Uuid::new_v4());
    let started = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));

    let lead = |started: Arc<AtomicUsize>,
                active: Arc<AtomicUsize>,
                max_active: Arc<AtomicUsize>| {
        move |mut stop: watch::Receiver<bool>| {
            let started = started.clone();
            let active = active.clone();
            let max_active = max_active.clone();
            Box::pin(async move {
                started.fetch_add(1, Ordering::SeqCst);
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now, Ordering::SeqCst);
                while !*stop.borrow() {
                    if stop.changed().await.is_err() {
                        break;
                    }
                }
                active.fetch_sub(1, Ordering::SeqCst);
            }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        }
    };

    let first = Elector::new(&dsn, &lock);
    let second = Elector::new(&dsn, &lock);
    let (tx1, rx1) = watch::channel(false);
    let (tx2, rx2) = watch::channel(false);
    let task1 = tokio::spawn({
        let lead = lead(started.clone(), active.clone(), max_active.clone());
        async move { first.run_until(lead, rx1).await }
    });

    let wait_started = |target: usize| {
        let started = started.clone();
        async move {
            for _ in 0..200 {
                if started.load(Ordering::SeqCst) >= target {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("leader did not start {target} times");
        }
    };
    wait_started(1).await;
    // Start the second replica only after the first leads, so the handover
    // direction is deterministic: first -> second.
    let task2 = tokio::spawn({
        let lead = lead(started.clone(), active.clone(), max_active.clone());
        async move { second.run_until(lead, rx2).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(started.load(Ordering::SeqCst), 1);
    assert_eq!(active.load(Ordering::SeqCst), 1);

    let _ = tx1.send(true);
    task1.await.unwrap();
    wait_started(2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(active.load(Ordering::SeqCst), 1);
    assert_eq!(max_active.load(Ordering::SeqCst), 1);

    let _ = tx2.send(true);
    task2.await.unwrap();
    assert_eq!(active.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn postgres_pool_metrics_report_acquires_and_waits() {
    let Some(database) = TestSchema::new("pool-metrics").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let name = format!("pool-{}", Uuid::new_v4().simple());
    metrics::register_postgres_metrics(&name, database.pool.clone());

    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(database.pool.acquire().await.unwrap());
    }
    let pool = database.pool.clone();
    let waiter = tokio::spawn(async move {
        let connection = pool.acquire().await.unwrap();
        drop(connection);
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    held.clear();
    waiter.await.unwrap();

    let stats = database.pool.stats();
    assert!(stats.acquires >= 5, "{stats:?}");
    assert!(stats.waits >= 1, "{stats:?}");
    assert!(stats.wait_time > Duration::ZERO, "{stats:?}");

    let text = metrics::render().await;
    assert!(
        text.contains("# TYPE db_pool_acquires_total counter"),
        "{text}"
    );
    assert!(
        text.contains(&format!("db_pool_acquires_total{{pool=\"{name}\"}}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("db_pool_waits_total{{pool=\"{name}\"}}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("db_pool_wait_seconds_total{{pool=\"{name}\"}}")),
        "{text}"
    );

    database.cleanup().await;
}
