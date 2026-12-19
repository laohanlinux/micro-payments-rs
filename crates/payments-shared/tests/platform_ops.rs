//! Health probes, the outbox relay, and PostgreSQL pool metrics.

use std::{
    collections::BTreeMap,
    str::FromStr as _,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::Response,
};
use chrono::Utc;
use http_body_util::BodyExt as _;
use payments_shared::{
    db::migrations,
    platform::{
        health::{self, Check, Probes},
        metrics, nats,
        outbox::Relay,
    },
};
use serde_json::{Value, json};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tower::ServiceExt as _;
use uuid::Uuid;

const ADMIN_SETUP_LOCK: i64 = 0x6d69_6372_6f5f_7464;

const TEST_MIGRATIONS: &[migrations::Migration] = &[migrations::Migration {
    version: 1,
    name: "outbox",
    up: r#"
    CREATE TABLE outbox (
        seq           bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        event_id      uuid        NOT NULL UNIQUE,
        subject       text        NOT NULL,
        payload       json        NOT NULL,
        created_at    timestamptz NOT NULL DEFAULT now(),
        published_at  timestamptz,
        trace_context jsonb       NOT NULL DEFAULT '{}'
    );
    CREATE INDEX outbox_unpublished_idx ON outbox (seq) WHERE published_at IS NULL;
    "#,
    down: "DROP TABLE outbox",
}];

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
        migrations::run(&pool, TEST_MIGRATIONS)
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
    sqlx::query(
        "INSERT INTO outbox (event_id, subject, payload, trace_context) VALUES ($1, $2, $3::json, $4)",
    )
    .bind(event_id)
    .bind(&subject)
    .bind(json!({"id": event_id, "type": "test.v1"}).to_string())
    .bind(json!({}))
    .execute(&database.pool)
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
async fn postgres_pool_metrics_report_connections() {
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
    assert_eq!(database.pool.size(), 4);
    assert_eq!(database.pool.num_idle(), 0);

    let text = metrics::render().await;
    assert!(text.contains("# TYPE db_pool_max_conns gauge"), "{text}");
    assert!(
        text.contains("# TYPE db_pool_acquired_conns gauge"),
        "{text}"
    );
    assert!(
        text.contains(&format!("db_pool_max_conns{{pool=\"{name}\"}} 4")),
        "{text}"
    );
    assert!(
        text.contains(&format!("db_pool_acquired_conns{{pool=\"{name}\"}} 4")),
        "{text}"
    );

    drop(held);
    database.cleanup().await;
}
