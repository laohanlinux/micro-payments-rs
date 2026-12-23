//! Webhook service coverage: config, signatures, URL rules, delivery worker,
//! fan-out, gRPC handlers, and DAO queries.

mod common;
use common::Signer;

use std::{
    collections::BTreeMap,
    str::FromStr as _,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_nats::jetstream::{self, stream::Config as StreamConfig};
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
};
use base64::Engine as _;
use chrono::{TimeDelta, Utc};
use payments_shared::{
    db::migrations,
    events::{Event, transfer as transfer_events},
    money::Currency,
    platform::{
        authn::Verifier,
        config::Env,
        errors::{AppError, ErrorCode},
        rpc,
    },
};
use rust_micro::{
    Context, broker::memory::MemoryBroker, cmd::Config as MicroConfig,
    registry::memory::MemoryRegistry, service::Service as MicroService,
    transport::memory::MemoryTransport,
};
use serde_json::Value;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;
use webhook::{
    self,
    config::{self, LogFormat, parse_durations},
    dao::{
        CreateEndpointParams, DeleteEndpointParams, FanOutParams, ListDeliveriesParams,
        RecordAttemptParams, ReplayParams,
    },
    domain::{
        EVENT_TYPES, FanOut, SignatureError, Worker,
        client::{check_addr, check_url},
        new_client, new_secret, sign, verify,
    },
    handler::{WebhookServiceClient, pb},
};

const ADMIN_SETUP_LOCK: i64 = 0x6d69_6372_6f5f_7464;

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
            "micro_payments_webhook_{prefix}_{}_{}",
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
        migrations::run(&pool, webhook::MIGRATIONS)
            .await
            .expect("apply webhook migrations");
        Some(Self { pool, admin, name })
    }

    async fn cleanup(self) {
        self.pool.close().await;
        let drop = format!(r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#, self.name);
        let _ = sqlx::query(&drop).execute(&self.admin).await;
        self.admin.close().await;
    }
}

// ---------- config ----------

#[test]
fn config_has_the_go_defaults() {
    let vars = BTreeMap::from([
        (
            "WEBHOOK_DATABASE_URL".to_owned(),
            "postgres://localhost/webhook".to_owned(),
        ),
        (
            "WEBHOOK_AUTH_PUBLIC_KEY_FILE".to_owned(),
            "key.pem".to_owned(),
        ),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let config = config::load(&mut env).unwrap();
    assert_eq!(config.http_addr, ":8085");
    assert_eq!(config.grpc_addr, ":9085");
    assert_eq!(config.db_max_conns, 10);
    assert_eq!(config.nats_url, "nats://localhost:4222");
    assert_eq!(config.tls_dir, "secrets/tls/webhook");
    assert_eq!(config.internal_addr, ":9095");
    assert_eq!(config.retry_schedule.len(), 7);
    assert_eq!(config.retry_schedule[0], Duration::from_secs(5));
    assert_eq!(config.retry_schedule[6], Duration::from_secs(10 * 60 * 60));
    assert_eq!(config.log_format, LogFormat::Text);
}

#[test]
fn config_parses_retry_schedule_and_reports_errors() {
    assert_eq!(
        parse_durations("5s, 1m,1h"),
        Some(vec![
            Duration::from_secs(5),
            Duration::from_secs(60),
            Duration::from_secs(3600)
        ])
    );
    assert!(parse_durations("5s,nope").is_none());

    let vars = BTreeMap::from([
        (
            "WEBHOOK_DATABASE_URL".to_owned(),
            "postgres://localhost/webhook".to_owned(),
        ),
        (
            "WEBHOOK_AUTH_PUBLIC_KEY_FILE".to_owned(),
            "key.pem".to_owned(),
        ),
        ("WEBHOOK_DB_MAX_CONNS".to_owned(), "500".to_owned()),
        ("WEBHOOK_RETRY_SCHEDULE".to_owned(), "5s,bad".to_owned()),
        ("LOG_LEVEL".to_owned(), "verbose".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let error = match config::load(&mut env) {
        Ok(_) => panic!("the configuration should be refused"),
        Err(error) => error,
    };
    let message = error.to_string();
    for key in [
        "WEBHOOK_DB_MAX_CONNS:",
        "WEBHOOK_RETRY_SCHEDULE:",
        "LOG_LEVEL:",
    ] {
        assert!(message.contains(key), "{message:?} misses {key}");
    }
}

// ---------- signature ----------

#[test]
fn signatures_match_standard_webhooks() {
    let secret = new_secret();
    assert!(secret.starts_with("whsec_"));
    let now = Utc::now();
    let body = br#"{"type":"transfer.completed.v1","data":{"amount":1500}}"#;
    let signed = |secret: &str, at: chrono::DateTime<Utc>| {
        let mut headers = http::HeaderMap::new();
        sign(&mut headers, secret, "evt_1", at, body).unwrap();
        headers
    };

    let valid = signed(&secret, now);
    assert_eq!(verify(&valid, &secret, body, now), Ok(()));

    // An attacker re-sends an old message, with a fresh timestamp.
    let mut retimed = signed(&secret, now - TimeDelta::hours(1));
    retimed.insert(
        "webhook-timestamp",
        now.timestamp().to_string().parse().unwrap(),
    );

    let tampered = br#"{"type":"transfer.completed.v1","data":{"amount":9999}}"#;
    assert_eq!(
        verify(&valid, &secret, tampered, now),
        Err(SignatureError::NoMatch)
    );
    assert_eq!(
        verify(&signed(&new_secret(), now), &secret, body, now),
        Err(SignatureError::NoMatch)
    );
    assert_eq!(
        verify(
            &signed(&secret, now - TimeDelta::minutes(10)),
            &secret,
            body,
            now
        ),
        Err(SignatureError::Timestamp)
    );
    assert_eq!(
        verify(&retimed, &secret, body, now),
        Err(SignatureError::NoMatch)
    );
    assert_eq!(
        verify(&http::HeaderMap::new(), &secret, body, now),
        Err(SignatureError::MissingHeaders)
    );
}

// ---------- URL rules ----------

#[test]
fn urls_must_be_public_http_or_https() {
    assert!(check_url("https://example.com/hook", true).is_ok());
    assert!(check_url("http://example.com/hook", false).is_ok());
    assert_eq!(
        check_url("http://example.com/hook", true),
        Err("must be https".to_owned())
    );
    assert_eq!(
        check_url("ftp://example.com/hook", false),
        Err("must be an absolute http or https URL".to_owned())
    );
    assert_eq!(
        check_url("not a url", false),
        Err("must be an absolute http or https URL".to_owned())
    );
    assert_eq!(
        check_url("https://user:secret@example.com/hook", true),
        Err("must not contain a username or password".to_owned())
    );

    let link_local = "169.254.169.254".parse().unwrap();
    assert!(check_addr(link_local, false).is_err());
    assert!(check_addr("127.0.0.1".parse().unwrap(), false).is_ok());
    assert!(check_addr("127.0.0.1".parse().unwrap(), true).is_err());
    assert!(check_addr("10.0.0.1".parse().unwrap(), false).is_ok());
    assert!(check_addr("10.0.0.1".parse().unwrap(), true).is_err());
    assert!(check_addr("0.0.0.0".parse().unwrap(), false).is_err());
    assert!(check_addr("::1".parse().unwrap(), true).is_err());
    assert!(check_addr("8.8.8.8".parse().unwrap(), true).is_ok());
}

// ---------- worker ----------

struct ReceiverState {
    secret: String,
    fails: i32,
    delay: Duration,
    got: AtomicI32,
}

async fn receive(
    State(state): State<Arc<ReceiverState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    if let Err(error) = verify(&headers, &state.secret, &body, Utc::now()) {
        return (StatusCode::UNAUTHORIZED, format!("{error}")).into_response();
    }
    let count = state.got.fetch_add(1, Ordering::SeqCst) + 1;
    if !state.delay.is_zero() {
        tokio::time::sleep(state.delay).await;
    }
    if count <= state.fails {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    } else {
        StatusCode::NO_CONTENT.into_response()
    }
}

async fn start_receiver(
    secret: String,
    fails: i32,
    delay: Duration,
) -> (String, Arc<ReceiverState>, tokio::task::JoinHandle<()>) {
    let state = Arc::new(ReceiverState {
        secret,
        fails,
        delay,
        got: AtomicI32::new(0),
    });
    let app = Router::new()
        .route("/hook", post(receive))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}/hook"), state, task)
}

#[tokio::test]
async fn worker_retries_then_succeeds_or_gives_up() {
    let Some(database) = TestSchema::new("worker").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    for (name, fails, state, last_status) in [
        ("fails twice, then works", 2, "succeeded", 204),
        ("never works", 100, "failed", 503),
    ] {
        let secret = new_secret();
        let (url, receiver, server) = start_receiver(secret.clone(), fails, Duration::ZERO).await;
        let user = Uuid::new_v4();
        let endpoint = webhook::dao::create_endpoint(
            &database.pool,
            CreateEndpointParams {
                id: Uuid::new_v4(),
                user_id: user,
                url,
                event_types: EVENT_TYPES
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                secret,
            },
        )
        .await
        .unwrap();
        webhook::dao::fan_out(
            &database.pool,
            FanOutParams {
                user_id: user,
                event_id: Uuid::new_v4(),
                event_type: transfer_events::COMPLETED.to_owned(),
                payload: br#"{"amount":1500}"#.to_vec(),
            },
        )
        .await
        .unwrap();

        let mut worker = Worker::new(database.pool.clone(), new_client(false));
        worker.schedule = vec![Duration::from_millis(1), Duration::from_millis(1)];
        for _ in 0..4 {
            worker.deliver_due().await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let log = webhook::dao::list_deliveries(
            &database.pool,
            ListDeliveriesParams {
                user_id: user,
                endpoint_id: endpoint.id,
            },
        )
        .await
        .unwrap();
        assert_eq!(log.len(), 1, "{name}");
        let delivery = &log[0];
        assert_eq!(receiver.got.load(Ordering::SeqCst), 3, "{name}");
        assert_eq!(delivery.attempts, 3, "{name}");
        assert_eq!(delivery.state, state, "{name}");
        assert_eq!(delivery.last_status, last_status, "{name}");
        server.abort();
    }

    database.cleanup().await;
}

#[tokio::test]
async fn worker_sends_a_claimed_batch_concurrently() {
    let Some(database) = TestSchema::new("worker-batch").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let secret = new_secret();
    let (url, receiver, server) =
        start_receiver(secret.clone(), 0, Duration::from_millis(300)).await;
    let user = Uuid::new_v4();
    webhook::dao::create_endpoint(
        &database.pool,
        CreateEndpointParams {
            id: Uuid::new_v4(),
            user_id: user,
            url,
            event_types: vec![transfer_events::COMPLETED.to_owned()],
            secret,
        },
    )
    .await
    .unwrap();
    for _ in 0..4 {
        webhook::dao::fan_out(
            &database.pool,
            FanOutParams {
                user_id: user,
                event_id: Uuid::new_v4(),
                event_type: transfer_events::COMPLETED.to_owned(),
                payload: br#"{"amount":1500}"#.to_vec(),
            },
        )
        .await
        .unwrap();
    }

    let mut worker = Worker::new(database.pool.clone(), new_client(false));
    worker.batch_size = 4;
    let started = std::time::Instant::now();
    assert_eq!(worker.deliver_due().await.unwrap(), 4);
    let elapsed = started.elapsed();
    assert_eq!(receiver.got.load(Ordering::SeqCst), 4);
    assert!(
        elapsed < Duration::from_millis(900),
        "batch was sent sequentially: {elapsed:?}"
    );
    let succeeded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_deliveries
         WHERE state = 'succeeded' AND last_status = 204",
    )
    .fetch_one(&database.pool)
    .await
    .unwrap();
    assert_eq!(succeeded, 4);

    server.abort();
    database.cleanup().await;
}

// ---------- fan-out ----------

fn transfer_event() -> Event<transfer_events::Transfer> {
    Event::new(
        transfer_events::COMPLETED,
        Uuid::new_v4(),
        transfer_events::Transfer {
            id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            from_wallet_id: Uuid::new_v4(),
            to_wallet_id: Uuid::new_v4(),
            amount: 1500,
            currency: Currency::USD,
            state: "completed".to_owned(),
            failure_reason: String::new(),
        },
    )
}

#[tokio::test]
async fn fan_out_writes_deliveries_once_per_endpoint_and_event() {
    let Some(database) = TestSchema::new("fanout").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let event = transfer_event();
    let user_id = event.data.user_id;
    let envelope = event.clone().into_envelope().unwrap();
    let payload = serde_json::to_vec(&envelope).unwrap();

    let endpoint = webhook::dao::create_endpoint(
        &database.pool,
        CreateEndpointParams {
            id: Uuid::new_v4(),
            user_id,
            url: "https://example.com/hook".to_owned(),
            event_types: vec![transfer_events::COMPLETED.to_owned()],
            secret: new_secret(),
        },
    )
    .await
    .unwrap();
    let woke = Arc::new(AtomicBool::new(false));
    let wake_flag = woke.clone();
    let fanout = FanOut::new(
        database.pool.clone(),
        Arc::new(move || wake_flag.store(true, Ordering::SeqCst)),
    );

    assert_eq!(fanout.fan_out(&payload).await.unwrap(), 1);
    assert_eq!(fanout.fan_out(&payload).await.unwrap(), 0);
    let stored: Vec<u8> = sqlx::query_scalar(
        "SELECT payload FROM webhook_deliveries WHERE endpoint_id = $1 AND event_id = $2",
    )
    .bind(endpoint.id)
    .bind(envelope.id)
    .fetch_one(&database.pool)
    .await
    .unwrap();
    let stored: Value = serde_json::from_slice(&stored).unwrap();
    assert_eq!(stored["id"], envelope.id.to_string());
    assert_eq!(stored["type"], transfer_events::COMPLETED);
    assert_eq!(stored["data"]["amount"], 1500);
    assert!(stored["created_at"].is_string());

    let error = fanout.fan_out(b"not json").await.unwrap_err();
    assert_eq!(error.code(), ErrorCode::Undecodable.code());

    database.cleanup().await;
}

#[tokio::test]
async fn fan_out_consumes_transfer_events_from_jetstream() {
    let Some(url) = std::env::var("MICRO_PAYMENTS_TEST_NATS_URL").ok() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_NATS_URL is not set");
        return;
    };
    let Some(database) = TestSchema::new("fanout-nats").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let client = payments_shared::platform::nats::connect(&url, "webhook-test")
        .await
        .unwrap();
    let jetstream = jetstream::new(client);
    let stream_name = format!("TEST_{}", Uuid::new_v4().simple());
    let subject = format!("webhook.test.{}", Uuid::new_v4().simple());
    jetstream
        .get_or_create_stream(StreamConfig {
            name: stream_name.clone(),
            subjects: vec![subject.clone()],
            storage: async_nats::jetstream::stream::StorageType::Memory,
            ..Default::default()
        })
        .await
        .unwrap();

    let event = transfer_event();
    let mut second_event = event.clone();
    second_event.id = Uuid::now_v7();
    let user_id = event.data.user_id;
    webhook::dao::create_endpoint(
        &database.pool,
        CreateEndpointParams {
            id: Uuid::new_v4(),
            user_id,
            url: "https://example.com/hook".to_owned(),
            event_types: vec![transfer_events::COMPLETED.to_owned()],
            secret: new_secret(),
        },
    )
    .await
    .unwrap();

    let woke = Arc::new(AtomicBool::new(false));
    let wake_flag = woke.clone();
    let fanout = FanOut::new(
        database.pool.clone(),
        Arc::new(move || wake_flag.store(true, Ordering::SeqCst)),
    );
    let handle = fanout
        .consume(&jetstream, &stream_name, &[subject.as_str()])
        .await
        .unwrap();
    let envelope = event.into_envelope().unwrap();
    let ack = jetstream
        .publish(
            subject.clone(),
            serde_json::to_vec(&envelope).unwrap().into(),
        )
        .await
        .unwrap();
    ack.await.unwrap();

    let mut created = false;
    for _ in 0..200 {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM webhook_deliveries WHERE event_id = $1")
                .bind(envelope.id)
                .fetch_one(&database.pool)
                .await
                .unwrap();
        if count > 0 {
            created = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(created, "delivery was not created");
    assert!(woke.load(Ordering::SeqCst));

    let stream = jetstream.get_stream(&stream_name).await.unwrap();
    assert_eq!(
        stream
            .consumer_info("webhook")
            .await
            .unwrap()
            .config
            .max_deliver,
        -1
    );
    stream.delete_consumer("webhook").await.unwrap();
    for _ in 0..500 {
        if stream.consumer_info("webhook").await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        stream.consumer_info("webhook").await.is_ok(),
        "consumer was not recreated"
    );

    woke.store(false, Ordering::SeqCst);
    let second_envelope = second_event.into_envelope().unwrap();
    let ack = jetstream
        .publish(
            subject.clone(),
            serde_json::to_vec(&second_envelope).unwrap().into(),
        )
        .await
        .unwrap();
    ack.await.unwrap();
    let mut recovered = false;
    for _ in 0..500 {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM webhook_deliveries WHERE event_id = $1")
                .bind(second_envelope.id)
                .fetch_one(&database.pool)
                .await
                .unwrap();
        if count > 0 {
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        recovered,
        "delivery after consumer recovery was not created"
    );
    for _ in 0..200 {
        if woke.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(woke.load(Ordering::SeqCst));

    handle.stop().await;

    database.cleanup().await;
}

// ---------- gRPC ----------

fn key_pem(seed: u8) -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend(std::iter::repeat_n(seed, 32));
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!(
        "-----BEGIN PRIVATE KEY-----
{body}
-----END PRIVATE KEY-----\n"
    )
    .into_bytes()
}

fn signer() -> Signer {
    Signer::from_pem(&key_pem(9), Duration::from_secs(900)).unwrap()
}

fn verifier() -> Verifier {
    Verifier::from_public_key(signer().public_key()).unwrap()
}

fn token(user: Uuid) -> String {
    signer().issue(user, Utc::now(), &[]).unwrap()
}

fn wake_flag() -> (Arc<dyn Fn() + Send + Sync>, Arc<AtomicBool>) {
    let woke = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&woke);
    (Arc::new(move || flag.store(true, Ordering::SeqCst)), woke)
}

async fn start(service: webhook::domain::Service) -> (MicroService, WebhookServiceClient) {
    let rpc = MicroService::builder()
        .name("webhook")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    webhook::handler::webhook_service::register(rpc.server(), service, verifier()).unwrap();
    rpc.start().await.unwrap();
    let client = WebhookServiceClient::new(rpc.client().clone(), "webhook");
    (rpc, client)
}

fn authorized(token: &str) -> Context {
    let mut ctx = Context::new(rust_micro::util::unique_id(""));
    ctx.set_value("Authorization", format!("Bearer {token}"));
    ctx
}

fn anonymous() -> Context {
    Context::new(rust_micro::util::unique_id(""))
}

fn check<T: rpc::HasResult>(result: rust_micro::Result<T>) -> Result<T, AppError> {
    rpc::check(result)
}

#[tokio::test]
async fn grpc_api_manages_endpoints_deliveries_and_replays() {
    let Some(database) = TestSchema::new("grpc-api").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (wake, woke) = wake_flag();
    let (rpc, webhooks) = start(webhook::domain::Service::new(
        database.pool.clone(),
        false,
        wake,
    ))
    .await;
    let user = Uuid::new_v4();
    let user_token = token(user);

    let anonymous_error = check(
        webhooks
            .create_endpoint(
                &anonymous(),
                &pb::CreateEndpointRequest {
                    url: "https://example.com/hook".to_owned(),
                    event_types: vec![transfer_events::COMPLETED.to_owned()],
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(anonymous_error.status(), 401);
    assert_eq!(anonymous_error.code(), ErrorCode::Unauthenticated.code());

    let bad = check(
        webhooks
            .create_endpoint(
                &authorized(&user_token),
                &pb::CreateEndpointRequest {
                    url: "ftp://example.com/hook".to_owned(),
                    event_types: vec!["unknown.event".to_owned()],
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(bad.status(), 422);
    assert_eq!(bad.code(), ErrorCode::InvalidInput.code());
    let fields = bad.fields().expect("validation fields");
    assert!(fields.contains_key("url"), "{fields:?}");
    assert!(fields.contains_key("event_types"), "{fields:?}");

    let created = webhooks
        .create_endpoint(
            &authorized(&user_token),
            &pb::CreateEndpointRequest {
                url: "https://example.com/hook".to_owned(),
                event_types: vec![transfer_events::COMPLETED.to_owned()],
            },
        )
        .await
        .unwrap();
    let endpoint = created.endpoint.unwrap();
    assert_eq!(endpoint.url, "https://example.com/hook");
    assert_eq!(endpoint.user_id, user.to_string());
    assert!(endpoint.secret.starts_with("whsec_"));
    let endpoint_id = endpoint.id.clone();

    let listed = webhooks
        .list_endpoints(&authorized(&user_token), &pb::ListEndpointsRequest {})
        .await
        .unwrap();
    let endpoints = listed.endpoints;
    assert_eq!(endpoints.len(), 1);
    assert_eq!(endpoints[0].id, endpoint_id);
    assert_eq!(endpoints[0].url, "https://example.com/hook");

    // Fan out an event for this user, then list deliveries and replay one.
    let fanout = FanOut::new(database.pool.clone(), Arc::new(|| {}));
    let caller_event = Event::new(
        transfer_events::COMPLETED,
        Uuid::new_v4(),
        transfer_events::Transfer {
            id: Uuid::new_v4(),
            user_id: user,
            from_wallet_id: Uuid::new_v4(),
            to_wallet_id: Uuid::new_v4(),
            amount: 1500,
            currency: Currency::USD,
            state: "completed".to_owned(),
            failure_reason: String::new(),
        },
    )
    .into_envelope()
    .unwrap();
    assert_eq!(
        fanout
            .fan_out(&serde_json::to_vec(&caller_event).unwrap())
            .await
            .unwrap(),
        1
    );

    let deliveries = webhooks
        .list_deliveries(
            &authorized(&user_token),
            &pb::ListDeliveriesRequest {
                endpoint_id: endpoint_id.clone(),
            },
        )
        .await
        .unwrap();
    let log = deliveries.deliveries;
    assert_eq!(log.len(), 1);
    let delivery_id = log[0].id.clone();

    let bad_query = check(
        webhooks
            .list_deliveries(
                &authorized(&user_token),
                &pb::ListDeliveriesRequest {
                    endpoint_id: "nope".to_owned(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(bad_query.status(), 422);
    assert_eq!(bad_query.code(), ErrorCode::InvalidInput.code());
    assert!(
        bad_query
            .fields()
            .is_some_and(|fields| fields.contains_key("endpoint")),
        "{}",
        bad_query.message()
    );

    let replayed = webhooks
        .replay_delivery(
            &authorized(&user_token),
            &pb::ReplayDeliveryRequest {
                delivery_id: delivery_id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(replayed.id, delivery_id);
    assert_eq!(replayed.state, "pending");
    assert!(woke.load(Ordering::SeqCst));

    let other_replay = check(
        webhooks
            .replay_delivery(
                &authorized(&token(Uuid::new_v4())),
                &pb::ReplayDeliveryRequest {
                    delivery_id: delivery_id.clone(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(other_replay.status(), 404);
    assert_eq!(other_replay.code(), ErrorCode::NotFound.code());
    assert_eq!(other_replay.message(), "webhook delivery not found");

    webhooks
        .delete_endpoint(
            &authorized(&user_token),
            &pb::DeleteEndpointRequest {
                endpoint_id: endpoint_id.clone(),
            },
        )
        .await
        .unwrap();
    let deleted_again = check(
        webhooks
            .delete_endpoint(
                &authorized(&user_token),
                &pb::DeleteEndpointRequest {
                    endpoint_id: endpoint_id.clone(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(deleted_again.status(), 404);
    assert_eq!(deleted_again.code(), ErrorCode::NotFound.code());
    assert_eq!(deleted_again.message(), "webhook endpoint not found");

    rpc.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn webhook_queries_cover_fan_out_claims_attempts_and_replay() {
    let Some(db) = TestSchema::new("webhook").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let user_id = Uuid::new_v4();
    let endpoint_id = Uuid::new_v4();
    let endpoint = webhook::dao::create_endpoint(
        &db.pool,
        CreateEndpointParams {
            id: endpoint_id,
            user_id,
            url: "https://example.com/hooks".to_owned(),
            event_types: vec!["transfer.completed".to_owned()],
            secret: "whsec_test".to_owned(),
        },
    )
    .await
    .expect("create endpoint");
    assert_eq!(endpoint.secret, "whsec_test");
    let endpoints = webhook::dao::list_endpoints(&db.pool, user_id)
        .await
        .expect("list endpoints");
    assert_eq!(endpoints.len(), 1);
    assert_eq!(endpoints[0].id, endpoint_id);

    let event_id = Uuid::new_v4();
    let payload = br#"{"amount":500}"#.to_vec();
    assert_eq!(
        webhook::dao::fan_out(
            &db.pool,
            FanOutParams {
                event_id,
                event_type: "transfer.completed".to_owned(),
                payload: payload.clone(),
                user_id,
            },
        )
        .await
        .expect("fan out"),
        1
    );
    assert_eq!(
        webhook::dao::fan_out(
            &db.pool,
            FanOutParams {
                event_id,
                event_type: "transfer.completed".to_owned(),
                payload,
                user_id,
            },
        )
        .await
        .expect("duplicate fan out"),
        0
    );

    let claimed = webhook::dao::claim_due(&db.pool, 10)
        .await
        .expect("claim due");
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].event_id, event_id);
    assert_eq!(claimed[0].url, "https://example.com/hooks");
    assert_eq!(claimed[0].secret, "whsec_test");
    assert!(
        webhook::dao::claim_due(&db.pool, 10)
            .await
            .expect("lease held")
            .is_empty()
    );

    webhook::dao::record_attempt(
        &db.pool,
        RecordAttemptParams {
            state: "failed".to_owned(),
            retry_in_seconds: 0.0,
            last_status: 500,
            last_error: "upstream failed".to_owned(),
            last_response_ms: 42,
            id: claimed[0].id,
        },
    )
    .await
    .expect("record attempt");
    let deliveries = webhook::dao::list_deliveries(
        &db.pool,
        ListDeliveriesParams {
            user_id,
            endpoint_id,
        },
    )
    .await
    .expect("list deliveries");
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].state, "failed");
    assert_eq!(deliveries[0].attempts, 1);
    assert_eq!(deliveries[0].last_status, 500);
    assert_eq!(deliveries[0].last_response_ms, 42);

    assert_eq!(
        webhook::dao::replay(
            &db.pool,
            ReplayParams {
                id: claimed[0].id,
                user_id,
            },
        )
        .await
        .expect("replay delivery"),
        1
    );
    assert_eq!(
        webhook::dao::claim_due(&db.pool, 10)
            .await
            .expect("replayed delivery is due")
            .len(),
        1
    );

    assert_eq!(
        webhook::dao::delete_endpoint(
            &db.pool,
            DeleteEndpointParams {
                id: endpoint_id,
                user_id: Uuid::new_v4(),
            },
        )
        .await
        .expect("delete another user's endpoint"),
        0
    );
    assert_eq!(
        webhook::dao::delete_endpoint(
            &db.pool,
            DeleteEndpointParams {
                id: endpoint_id,
                user_id
            },
        )
        .await
        .expect("delete endpoint"),
        1
    );
    assert!(
        webhook::dao::list_deliveries(
            &db.pool,
            ListDeliveriesParams {
                user_id,
                endpoint_id,
            },
        )
        .await
        .expect("deliveries disappeared with the endpoint")
        .is_empty()
    );
    db.cleanup().await;
}
