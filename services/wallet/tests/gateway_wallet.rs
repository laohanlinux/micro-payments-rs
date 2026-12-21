//! Gateway wallet routes over rust-micro gRPC.

mod common;
use common::Signer;

use std::{
    str::FromStr as _,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use base64::Engine as _;
use chrono::Utc;
use gateway::{self, GatewayConfig};
use http_body_util::BodyExt;
use payments_shared::{
    db::migrations,
    money::provider::Static,
    platform::{authn::Verifier, errors::ErrorCode, idempotency::Store as KeyStore},
};
use rust_micro::{
    broker::memory::MemoryBroker, cmd::Config as MicroConfig, registry::memory::MemoryRegistry,
    service::Service as MicroService, transport::memory::MemoryTransport,
};
use serde_json::{Value, json};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tower::ServiceExt as _;
use uuid::Uuid;
use wallet::{
    self,
    domain::{Service as WalletService, Store as WalletStore},
    handler::WalletServiceClient,
};

const ADMIN_SETUP_LOCK: i64 = 0x6d69_6372_6f5f_7464;
const RATES: &str = r#"{"USD/EUR":"0.9215","EUR/USD":"1.0852"}"#;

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
            "micro_payments_gateway_{prefix}_{}_{}",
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
        migrations::run(&pool, wallet::MIGRATIONS)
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

fn request(
    method: &str,
    uri: &str,
    token: Option<&str>,
    key: Option<&str>,
    body: Value,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    builder
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}

async fn read_body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

#[tokio::test]
async fn gateway_wallet_routes_translate_rust_micro_grpc() {
    let Some(database) = TestSchema::new("wallet").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let wallet_service = WalletService::new(WalletStore::new(database.pool.clone())).with_fx(
        Arc::new(Static::from_json(RATES).unwrap()),
        Duration::from_secs(60),
        50,
    );
    let micro = MicroService::builder()
        .name("wallet")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    wallet::handler::wallet_service::register(
        micro.server(),
        wallet_service.clone(),
        KeyStore::new(database.pool.clone()),
        verifier(),
    )
    .unwrap();
    wallet::handler::hold_service::register(micro.server(), wallet_service).unwrap();
    micro.start().await.unwrap();
    let client = WalletServiceClient::new(micro.client().clone(), "wallet");
    let gateway = gateway::new(GatewayConfig {
        wallet: Some(client),
        verifier: Some(verifier()),
        ..Default::default()
    });

    let user = Uuid::new_v4();
    let auth = token(user);
    let other = token(Uuid::new_v4());

    let created = gateway
        .clone()
        .oneshot(request(
            "POST",
            "/v1/wallets",
            Some(&auth),
            None,
            json!({"currency": "USD"}),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let location = created
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let body = read_body(created).await;
    assert_eq!(body["currency"], "USD");
    assert_eq!(body["owner_id"], user.to_string());
    assert!(body["id"].is_string());
    assert!(body["created_at"].is_string());
    let wallet_id = body["id"].as_str().unwrap().to_owned();
    assert_eq!(location, format!("/v1/wallets/{wallet_id}"));

    let fetched = gateway
        .clone()
        .oneshot(request("GET", &location, Some(&auth), None, json!({})))
        .await
        .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);
    assert_eq!(read_body(fetched).await["id"], wallet_id);

    let balance = gateway
        .clone()
        .oneshot(request(
            "GET",
            &format!("{location}/balance"),
            Some(&auth),
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(balance.status(), StatusCode::OK);
    let body = read_body(balance).await;
    assert_eq!(body["wallet_id"], wallet_id);
    assert_eq!(body["balance"]["amount"], 0);
    assert_eq!(body["balance"]["currency"], "USD");

    let deposit = gateway
        .clone()
        .oneshot(request(
            "POST",
            &format!("{location}/deposits"),
            Some(&auth),
            Some("deposit-1"),
            json!({"amount": 1050, "currency": "USD"}),
        ))
        .await
        .unwrap();
    assert_eq!(deposit.status(), StatusCode::CREATED);
    let body = read_body(deposit).await;
    assert_eq!(body["wallet_id"], wallet_id);
    assert_eq!(body["amount"]["amount"], 1050);
    assert_eq!(body["amount"]["currency"], "USD");
    assert!(body["transaction_id"].is_string());
    assert!(body["created_at"].is_string());

    let invalid = gateway
        .clone()
        .oneshot(request(
            "GET",
            "/v1/wallets/not-a-uuid",
            Some(&auth),
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = read_body(invalid).await;
    assert_eq!(body["error"]["code"], ErrorCode::InvalidInput.code());
    assert!(body["error"]["fields"]["wallet_id"].is_string());

    let hidden = gateway
        .clone()
        .oneshot(request("GET", &location, Some(&other), None, json!({})))
        .await
        .unwrap();
    assert_eq!(hidden.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        read_body(hidden).await["error"]["code"],
        ErrorCode::NotFound.code()
    );

    let anonymous = gateway
        .oneshot(request("GET", &location, None, None, json!({})))
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    micro.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn gateway_wallet_entries_statements_and_fx_translate_rust_micro_grpc() {
    let Some(database) = TestSchema::new("wallet-extra").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let wallet_service = WalletService::new(WalletStore::new(database.pool.clone())).with_fx(
        Arc::new(Static::from_json(RATES).unwrap()),
        Duration::from_secs(60),
        50,
    );
    let micro = MicroService::builder()
        .name("wallet")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    wallet::handler::wallet_service::register(
        micro.server(),
        wallet_service.clone(),
        KeyStore::new(database.pool.clone()),
        verifier(),
    )
    .unwrap();
    wallet::handler::hold_service::register(micro.server(), wallet_service).unwrap();
    micro.start().await.unwrap();
    let client = WalletServiceClient::new(micro.client().clone(), "wallet");
    let gateway = gateway::new(GatewayConfig {
        wallet: Some(client),
        verifier: Some(verifier()),
        ..Default::default()
    });

    let user = Uuid::new_v4();
    let auth = token(user);

    let created = gateway
        .clone()
        .oneshot(request(
            "POST",
            "/v1/wallets",
            Some(&auth),
            None,
            json!({"currency": "USD"}),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let usd = read_body(created).await["id"].as_str().unwrap().to_owned();
    let created = gateway
        .clone()
        .oneshot(request(
            "POST",
            "/v1/wallets",
            Some(&auth),
            None,
            json!({"currency": "EUR"}),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);

    let deposit = |key: &str| {
        request(
            "POST",
            &format!("/v1/wallets/{usd}/deposits"),
            Some(&auth),
            Some(key),
            json!({"amount": 20000, "currency": "USD"}),
        )
    };
    let first = gateway.clone().oneshot(deposit("deposit-1")).await.unwrap();
    assert_eq!(first.status(), StatusCode::CREATED);
    assert!(first.headers().get("Idempotent-Replayed").is_none());
    let first_body = read_body(first).await;
    let replay = gateway.clone().oneshot(deposit("deposit-1")).await.unwrap();
    assert_eq!(replay.status(), StatusCode::CREATED);
    assert_eq!(replay.headers().get("Idempotent-Replayed").unwrap(), "true");
    assert_eq!(read_body(replay).await, first_body);

    let entries = gateway
        .clone()
        .oneshot(request(
            "GET",
            &format!("/v1/wallets/{usd}/entries"),
            Some(&auth),
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(entries.status(), StatusCode::OK);
    let body = read_body(entries).await;
    let rows = body["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["direction"], "credit");
    assert_eq!(rows[0]["amount"]["amount"], 20000);
    assert_eq!(rows[0]["amount"]["currency"], "USD");
    assert!(rows[0]["transaction_id"].is_string());
    assert!(rows[0]["created_at"].is_string());
    assert!(body.get("next_cursor").is_none());

    let today = Utc::now().date_naive().to_string();
    let statement = gateway
        .clone()
        .oneshot(request(
            "GET",
            &format!("/v1/wallets/{usd}/statement.csv?from={today}&to={today}"),
            Some(&auth),
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(statement.status(), StatusCode::OK);
    assert_eq!(
        statement.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/csv; charset=utf-8"
    );
    assert_eq!(
        statement.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    assert_eq!(
        statement
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap(),
        format!("attachment; filename=\"statement-{today}-to-{today}.csv\"")
    );
    let bytes = statement.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(text.starts_with("date,description,amount,balance,currency,transaction_id\n"));
    assert!(text.contains("deposit,200.00,200.00,USD,"), "{text}");

    let no_conversions = gateway
        .clone()
        .oneshot(request(
            "GET",
            "/v1/fx/conversions",
            Some(&auth),
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(no_conversions.status(), StatusCode::OK);
    let body = read_body(no_conversions).await;
    assert_eq!(body["conversions"], json!([]));
    assert!(body.get("next_cursor").is_none());

    let quoted = gateway
        .clone()
        .oneshot(request(
            "POST",
            "/v1/fx/quotes",
            Some(&auth),
            None,
            json!({"from": "USD", "to": "EUR", "sell_amount": 10000, "buy_amount": 0}),
        ))
        .await
        .unwrap();
    assert_eq!(quoted.status(), StatusCode::CREATED);
    let quoted_body = read_body(quoted).await;
    assert_eq!(quoted_body["rate"], "0.9215");
    assert_eq!(quoted_body["sell"]["amount"], 10000);
    assert_eq!(quoted_body["buy"]["amount"], 9215);
    assert_eq!(quoted_body["fee"]["amount"], 50);
    assert!(quoted_body["id"].is_string());
    assert!(quoted_body["expires_at"].is_string());
    assert!(quoted_body.get("transaction_id").is_none());
    let quote_id = quoted_body["id"].as_str().unwrap().to_owned();

    let convert = || {
        request(
            "POST",
            "/v1/fx/conversions",
            Some(&auth),
            Some("convert-1"),
            json!({"quote_id": quote_id}),
        )
    };
    let converted = gateway.clone().oneshot(convert()).await.unwrap();
    assert_eq!(converted.status(), StatusCode::CREATED);
    assert!(converted.headers().get("Idempotent-Replayed").is_none());
    let converted_body = read_body(converted).await;
    assert!(converted_body["transaction_id"].is_string());
    assert_eq!(converted_body["id"], quote_id);
    let replay = gateway.clone().oneshot(convert()).await.unwrap();
    assert_eq!(replay.status(), StatusCode::CREATED);
    assert_eq!(replay.headers().get("Idempotent-Replayed").unwrap(), "true");
    assert_eq!(read_body(replay).await, converted_body);

    let history = gateway
        .clone()
        .oneshot(request(
            "GET",
            "/v1/fx/conversions?limit=10",
            Some(&auth),
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(history.status(), StatusCode::OK);
    let body = read_body(history).await;
    let rows = body["conversions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], converted_body["transaction_id"]);
    assert_eq!(rows[0]["quote_id"], quote_id);
    assert_eq!(rows[0]["sell"], json!({"amount": 10000, "currency": "USD"}));
    assert_eq!(rows[0]["buy"], json!({"amount": 9215, "currency": "EUR"}));
    assert_eq!(rows[0]["fee"], json!({"amount": 50, "currency": "USD"}));
    assert_eq!(rows[0]["rate"], "0.9215");
    assert_eq!(rows[0]["status"], "completed");
    assert!(rows[0]["created_at"].is_string());
    assert!(body.get("next_cursor").is_none());

    micro.stop().await.unwrap();
    database.cleanup().await;
}
