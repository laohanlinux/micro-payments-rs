//! Webhook service coverage: config, signatures, URL rules, delivery worker,
//! fan-out, and HTTP API.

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
    body::Body,
    extract::State,
    http::{HeaderMap, Request, StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use base64::Engine as _;
use chrono::{TimeDelta, Utc};
use http_body_util::BodyExt;
use micro_payments_rs::{
    db::{
        migrations,
        webhook::{CreateEndpointParams, FanOutParams, Queries, create_endpoint, fan_out},
    },
    events::{Event, transfer as transfer_events},
    money::Currency,
    platform::{authn::Verifier, config::Env},
    webhook::{
        API, EVENT_TYPES, FanOut, SignatureError, Worker,
        client::{check_addr, check_url},
        config::{self, LogFormat, parse_durations},
        new_client, new_secret, sign, verify,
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
        migrations::run(&pool, migrations::WEBHOOK)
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
    assert_eq!(config.db_max_conns, 10);
    assert_eq!(config.nats_url, "nats://localhost:4222");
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
    if count <= state.fails {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    } else {
        StatusCode::NO_CONTENT.into_response()
    }
}

async fn start_receiver(
    secret: String,
    fails: i32,
) -> (String, Arc<ReceiverState>, tokio::task::JoinHandle<()>) {
    let state = Arc::new(ReceiverState {
        secret,
        fails,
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
    let q = Queries::new(database.pool.clone());

    for (name, fails, state, last_status) in [
        ("fails twice, then works", 2, "succeeded", 204),
        ("never works", 100, "failed", 503),
    ] {
        let secret = new_secret();
        let (url, receiver, server) = start_receiver(secret.clone(), fails).await;
        let user = Uuid::new_v4();
        let endpoint = create_endpoint(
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
        fan_out(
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

        let mut worker = Worker::new(q.clone(), new_client(false));
        worker.schedule = vec![Duration::from_millis(1), Duration::from_millis(1)];
        for _ in 0..4 {
            worker.deliver_due().await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let log = q
            .list_deliveries(micro_payments_rs::db::webhook::ListDeliveriesParams {
                user_id: user,
                endpoint_id: endpoint.id,
            })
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
    let q = Queries::new(database.pool.clone());
    let event = transfer_event();
    let user_id = event.data.user_id;
    let envelope = event.clone().into_envelope().unwrap();
    let payload = serde_json::to_vec(&envelope).unwrap();

    let endpoint = create_endpoint(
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
        q.clone(),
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
    assert_eq!(error.code(), "undecodable");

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
    let client = micro_payments_rs::platform::nats::connect(&url, "webhook-test")
        .await
        .unwrap();
    let jetstream = jetstream::new(client);
    jetstream
        .get_or_create_stream(StreamConfig {
            name: "TRANSFER".to_owned(),
            subjects: vec!["transfer.events.>".to_owned()],
            storage: async_nats::jetstream::stream::StorageType::Memory,
            ..Default::default()
        })
        .await
        .unwrap();

    let q = Queries::new(database.pool.clone());
    let event = transfer_event();
    let user_id = event.data.user_id;
    create_endpoint(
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
        q.clone(),
        Arc::new(move || wake_flag.store(true, Ordering::SeqCst)),
    );
    let handle = fanout.consume(&jetstream).await.unwrap();
    let envelope = event.into_envelope().unwrap();
    let ack = jetstream
        .publish(
            transfer_events::subject(transfer_events::COMPLETED),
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
    handle.stop().await;

    database.cleanup().await;
}

// ---------- HTTP API ----------

fn key_pem(seed: u8) -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend(std::iter::repeat_n(seed, 32));
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n").into_bytes()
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

fn app(pool: &PgPool, production: bool, woke: Arc<AtomicBool>) -> Router {
    API::new(
        Queries::new(pool.clone()),
        production,
        Arc::new(move || woke.store(true, Ordering::SeqCst)),
        verifier(),
    )
    .router()
}

fn request(method: &str, uri: &str, token: Option<&str>, body: Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}

async fn read_body(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

#[tokio::test]
async fn http_api_manages_endpoints_deliveries_and_replays() {
    let Some(database) = TestSchema::new("api").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let woke = Arc::new(AtomicBool::new(false));
    let app = app(&database.pool, false, woke.clone());
    let user = Uuid::new_v4();
    let user_token = token(user);

    let anonymous = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/webhooks/endpoints",
            None,
            json!({"url": "https://example.com/hook", "event_types": [transfer_events::COMPLETED]}),
        ))
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    let bad = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/webhooks/endpoints",
            Some(&user_token),
            json!({"url": "ftp://example.com/hook", "event_types": ["unknown.event"]}),
        ))
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let fields = read_body(bad).await["error"]["fields"].clone();
    assert!(fields["url"].is_string());
    assert!(fields["event_types"].is_string());

    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/v1/webhooks/endpoints",
            Some(&user_token),
            json!({"url": "https://example.com/hook", "event_types": [transfer_events::COMPLETED]}),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let endpoint = read_body(created).await;
    assert_eq!(endpoint["url"], "https://example.com/hook");
    assert_eq!(endpoint["user_id"], user.to_string());
    assert!(endpoint["secret"].as_str().unwrap().starts_with("whsec_"));
    let endpoint_id = endpoint["id"].as_str().unwrap().to_owned();

    let listed = app
        .clone()
        .oneshot(request(
            "GET",
            "/v1/webhooks/endpoints",
            Some(&user_token),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let body = read_body(listed).await;
    let endpoints = body["endpoints"].as_array().unwrap();
    assert_eq!(endpoints.len(), 1);
    assert!(endpoints[0].get("secret").is_none());

    // Fan out an event for this user, then list deliveries and replay one.
    let fanout = FanOut::new(Queries::new(database.pool.clone()), Arc::new(|| {}));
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

    let deliveries = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/v1/webhooks/deliveries?endpoint={endpoint_id}"),
            Some(&user_token),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(deliveries.status(), StatusCode::OK);
    let body = read_body(deliveries).await;
    let log = body["deliveries"].as_array().unwrap();
    assert_eq!(log.len(), 1);
    let delivery_id = log[0]["id"].as_str().unwrap().to_owned();

    let bad_query = app
        .clone()
        .oneshot(request(
            "GET",
            "/v1/webhooks/deliveries?endpoint=nope",
            Some(&user_token),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(bad_query.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        read_body(bad_query).await["error"]["fields"]["endpoint"],
        "must be the ID of one of your endpoints"
    );

    let replayed = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/v1/webhooks/deliveries/{delivery_id}/replay"),
            Some(&user_token),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(replayed.status(), StatusCode::ACCEPTED);
    let body = read_body(replayed).await;
    assert_eq!(body["id"], delivery_id);
    assert_eq!(body["state"], "pending");
    assert!(woke.load(Ordering::SeqCst));

    let other_replay = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/v1/webhooks/deliveries/{delivery_id}/replay"),
            Some(&token(Uuid::new_v4())),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(other_replay.status(), StatusCode::NOT_FOUND);

    let deleted = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/v1/webhooks/endpoints/{endpoint_id}"),
            Some(&user_token),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let deleted_again = app
        .oneshot(request(
            "DELETE",
            &format!("/v1/webhooks/endpoints/{endpoint_id}"),
            Some(&user_token),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(deleted_again.status(), StatusCode::NOT_FOUND);

    database.cleanup().await;
}
