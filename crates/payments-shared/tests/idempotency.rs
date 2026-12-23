//! Idempotency store coverage.

use std::{
    str::FromStr as _,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use payments_shared::{
    db::migrations,
    platform::{
        errors::{AppError, ErrorCode},
        idempotency::{self, Key, Response, Store},
    },
};
use serde::Serialize;
use serde_json::json;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};

const ADMIN_SETUP_LOCK: i64 = 0x6d69_6372_6f5f_7464;

const TEST_MIGRATIONS: &[migrations::Migration] = &[migrations::Migration {
    version: 1,
    name: "idempotency_keys",
    up: r#"
    CREATE TABLE idempotency_keys (
        scope         text        NOT NULL,
        key           text        NOT NULL,
        fingerprint   bytea       NOT NULL,
        status        text        NOT NULL DEFAULT 'in_progress'
                                  CHECK (status IN ('in_progress', 'completed')),
        response_code integer,
        response_body bytea,
        created_at    timestamptz NOT NULL DEFAULT now(),
        locked_at     timestamptz NOT NULL DEFAULT now(),
        completed_at  timestamptz,
        expires_at    timestamptz NOT NULL,
        PRIMARY KEY (scope, key),
        CHECK ((status = 'completed') = (response_code IS NOT NULL AND response_body IS NOT NULL))
    );
    CREATE INDEX idempotency_keys_expires_at_idx ON idempotency_keys (expires_at);
    "#,
    down: "DROP TABLE idempotency_keys",
}];

#[derive(Serialize)]
struct Transfer {
    amount: i64,
}

fn key(value: &str, amount: i64) -> Key {
    Key::from_header(
        Some(value),
        "alice",
        "POST",
        "/v1/transfers",
        &Transfer { amount },
    )
    .expect("a valid key")
}

#[test]
fn fingerprints_are_stable_and_request_specific() {
    let first =
        idempotency::fingerprint("POST", "/v1/transfers", &Transfer { amount: 500 }).unwrap();
    let again =
        idempotency::fingerprint("POST", "/v1/transfers", &Transfer { amount: 500 }).unwrap();
    let amount =
        idempotency::fingerprint("POST", "/v1/transfers", &Transfer { amount: 900 }).unwrap();
    let path = idempotency::fingerprint("POST", "/v1/deposits", &Transfer { amount: 500 }).unwrap();
    let method =
        idempotency::fingerprint("PUT", "/v1/transfers", &Transfer { amount: 500 }).unwrap();

    assert_eq!(first, again);
    assert_ne!(first, amount);
    assert_ne!(first, path);
    assert_ne!(first, method);
}

#[test]
fn keys_need_a_header_of_one_to_255_characters() {
    for header in [None, Some("")] {
        let error = Key::from_header(
            header,
            "alice",
            "POST",
            "/v1/transfers",
            &Transfer { amount: 1 },
        )
        .expect_err("a missing key");
        assert_eq!(error.status(), 400);
        assert_eq!(error.code(), ErrorCode::IdempotencyKeyRequired.code());
    }

    let too_long = "k".repeat(256);
    assert!(
        Key::from_header(
            Some(&too_long),
            "alice",
            "POST",
            "/v1/transfers",
            &Transfer { amount: 1 }
        )
        .is_err()
    );
    assert!(
        Key::from_header(
            Some(&"k".repeat(255)),
            "alice",
            "POST",
            "/v1/transfers",
            &Transfer { amount: 1 }
        )
        .is_ok()
    );
}

#[test]
fn json_responses_end_with_a_newline_and_replays_say_so() {
    let response = Response::json(201, &json!({"run": 1})).unwrap();
    assert_eq!(response.body, b"{\"run\":1}\n");
    assert_eq!(response.status, 201);
    assert!(!response.replayed);

    let replayed = Response {
        replayed: true,
        ..response
    };
    let http = replayed.into_http();
    assert_eq!(http.status(), 201);
    assert_eq!(http.headers().get("Idempotent-Replayed").unwrap(), "true");
    assert_eq!(
        http.headers().get("Content-Type").unwrap(),
        "application/json"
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
            "micro_payments_idem_{prefix}_{}_{}",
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
async fn store_replays_completed_requests_and_refuses_reused_keys() {
    let Some(database) = TestSchema::new("replay").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let store = Store::new(database.pool.clone());
    let runs = Arc::new(AtomicUsize::new(0));

    let with_run = || {
        let runs = runs.clone();
        async move |_tx: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
            let run = runs.fetch_add(1, Ordering::SeqCst) + 1;
            Response::json(201, &json!({"run": run}))
        }
    };

    let first = store.run(&key("a", 500), with_run()).await.unwrap();
    assert_eq!(first.status, 201);
    assert_eq!(first.body, b"{\"run\":1}\n");
    assert!(!first.replayed);

    let replay = store.run(&key("a", 500), with_run()).await.unwrap();
    assert_eq!(replay.body, b"{\"run\":1}\n");
    assert!(replay.replayed);
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    let reused = store
        .run(&key("a", 900), with_run())
        .await
        .expect_err("a reused key");
    assert_eq!(reused.status(), 422);
    assert_eq!(reused.code(), ErrorCode::IdempotencyKeyReused.code());
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    database.cleanup().await;
}

#[tokio::test]
async fn a_failed_request_releases_its_key() {
    let Some(database) = TestSchema::new("release").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let store = Store::new(database.pool.clone());

    let failed = store
        .run(
            &key("b", 500),
            async |_tx: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
                Err::<Response, _>(AppError::from(ErrorCode::InsufficientFunds))
            },
        )
        .await;
    assert!(failed.is_err());

    let recovered = store
        .run(
            &key("b", 500),
            async |_tx: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
                Response::json(201, &json!({"run": 2}))
            },
        )
        .await
        .unwrap();
    assert_eq!(recovered.body, b"{\"run\":2}\n");
    assert!(!recovered.replayed);

    database.cleanup().await;
}

#[tokio::test]
async fn a_duplicate_while_the_first_is_running_is_in_progress() {
    let Some(database) = TestSchema::new("progress").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let store = Store::new(database.pool.clone());
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());

    let first_store = store.clone();
    let first_started = started.clone();
    let first_release = release.clone();
    let first = tokio::spawn(async move {
        first_store
            .run(&key("c", 500), async move |_tx| {
                first_started.notify_one();
                first_release.notified().await;
                Response::json(201, &json!({"run": 1}))
            })
            .await
    });
    started.notified().await;

    let duplicate = store
        .run(
            &key("c", 500),
            async |_tx: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
                Response::json(201, &json!({"run": 2}))
            },
        )
        .await
        .expect_err("a duplicate while running");
    assert_eq!(duplicate.status(), 409);
    assert_eq!(duplicate.code(), ErrorCode::RequestInProgress.code());

    release.notify_one();
    let response = first.await.unwrap().unwrap();
    assert_eq!(response.body, b"{\"run\":1}\n");

    database.cleanup().await;
}

#[tokio::test]
async fn an_expired_claim_cannot_release_a_newer_workers_claim() {
    let Some(database) = TestSchema::new("lease-race").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let store = Store::new(database.pool.clone());
    let first_started = Arc::new(tokio::sync::Notify::new());
    let first_release = Arc::new(tokio::sync::Notify::new());
    let second_started = Arc::new(tokio::sync::Notify::new());
    let second_release = Arc::new(tokio::sync::Notify::new());

    let first = {
        let store = store.clone();
        let started = first_started.clone();
        let release = first_release.clone();
        tokio::spawn(async move {
            store
                .run(&key("e", 500), async move |_tx| {
                    started.notify_one();
                    release.notified().await;
                    Err::<Response, _>(AppError::from(ErrorCode::InsufficientFunds))
                })
                .await
        })
    };
    first_started.notified().await;

    // Simulate the first request outliving its lease while still running.
    sqlx::query(
        "UPDATE idempotency_keys SET locked_at = now() - interval '2 minutes' WHERE key = 'e'",
    )
    .execute(&database.pool)
    .await
    .unwrap();

    let second = {
        let store = store.clone();
        let started = second_started.clone();
        let release = second_release.clone();
        tokio::spawn(async move {
            store
                .run(&key("e", 500), async move |_tx| {
                    started.notify_one();
                    release.notified().await;
                    Response::json(201, &json!({"run": "second"}))
                })
                .await
        })
    };
    second_started.notified().await;

    // The first worker fails and releases its expired claim. It must not
    // delete the live claim owned by the second worker.
    first_release.notify_one();
    assert!(first.await.unwrap().is_err());
    let live: Option<String> =
        sqlx::query_scalar("SELECT status FROM idempotency_keys WHERE key = 'e'")
            .fetch_optional(&database.pool)
            .await
            .unwrap();
    assert_eq!(live.as_deref(), Some("in_progress"));

    second_release.notify_one();
    let response = second.await.unwrap().unwrap();
    assert_eq!(response.body, b"{\"run\":\"second\"}\n");
    assert!(!response.replayed);

    database.cleanup().await;
}

#[tokio::test]
async fn expired_keys_are_cleaned_up() {
    let Some(database) = TestSchema::new("cleanup").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let store = Store::new(database.pool.clone());
    store
        .run(
            &key("d", 500),
            async |_tx: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
                Response::json(201, &json!({"run": 1}))
            },
        )
        .await
        .unwrap();
    sqlx::query("UPDATE idempotency_keys SET expires_at = now() - interval '1 minute'")
        .execute(&database.pool)
        .await
        .unwrap();
    assert_eq!(store.cleanup_once().await.unwrap(), 1);
    assert_eq!(store.cleanup_once().await.unwrap(), 0);

    database.cleanup().await;
}

#[tokio::test]
async fn redis_cache_replays_completed_responses_and_refuses_reused_keys() {
    let Some(database) = TestSchema::new("redis").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let Some(url) = std::env::var("MICRO_PAYMENTS_TEST_REDIS_URL").ok() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_REDIS_URL is not set");
        database.cleanup().await;
        return;
    };
    let client = redis::Client::open(url.as_str()).unwrap();
    let manager = client
        .get_connection_manager_lazy(redis::aio::ConnectionManagerConfig::new())
        .unwrap();
    let store = Store::with_cache(database.pool.clone(), manager);
    let value = format!("redis-{}", uuid::Uuid::new_v4());
    let runs = Arc::new(AtomicUsize::new(0));
    let with_run = || {
        let runs = runs.clone();
        async move |_tx: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
            let run = runs.fetch_add(1, Ordering::SeqCst) + 1;
            Response::json(201, &json!({"run": run}))
        }
    };

    let first = store.run(&key(&value, 500), with_run()).await.unwrap();
    let second = store.run(&key(&value, 500), with_run()).await.unwrap();
    assert!(second.replayed);
    assert_eq!(second.body, first.body);
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    // Even without the Postgres row, Redis replays the completed response.
    sqlx::query("DELETE FROM idempotency_keys WHERE key = $1")
        .bind(&value)
        .execute(&database.pool)
        .await
        .unwrap();
    let third = store.run(&key(&value, 500), with_run()).await.unwrap();
    assert!(third.replayed);
    assert_eq!(third.body, first.body);
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    let reused = store
        .run(&key(&value, 900), with_run())
        .await
        .expect_err("a reused key");
    assert_eq!(reused.status(), 422);
    assert_eq!(reused.code(), ErrorCode::IdempotencyKeyReused.code());
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    database.cleanup().await;
}
