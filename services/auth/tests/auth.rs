//! Auth service coverage: config, Argon2id, token signing, and (when a
//! database is configured) registration, login, refresh rotation, and HTTP.

use std::{
    collections::BTreeMap,
    str::FromStr as _,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use auth::{
    self,
    config::{self, LogFormat},
    dao::{self, CreateRefreshTokenParams, CreateUserParams},
    domain::{
        password,
        service::{Service, invalid_credentials, invalid_refresh_token},
        tokens::{self, Signer},
    },
    handler::AuthServiceClient,
};
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use base64::Engine as _;
use chrono::{TimeDelta, Utc};
use gateway::{self, GatewayConfig};
use http_body_util::BodyExt;
use notification::{AuthRpcUsers, Users as _, is_permanent};
use payments_shared::{
    db::migrations,
    platform::{
        authn::Verifier,
        config::Env,
        errors::{AppError, ErrorCode},
        micro,
        postgres::connect,
        rpc,
    },
};
use rust_micro::{
    broker::memory::MemoryBroker, cmd::Config as MicroConfig, registry::memory::MemoryRegistry,
    service::Service as MicroService, transport::memory::MemoryTransport,
};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tower::ServiceExt as _;
use tracing::Level;
use uuid::Uuid;

const ADMIN_SETUP_LOCK: i64 = 0x6d69_6372_6f5f_7464;
const PASSWORD: &str = "correct horse battery staple";
const GO_HASH: &str = "$argon2id$v=19$m=65536,t=3,p=4$Qwu3p2elzYjqDJLK7QXM6A$n3JHF2CBQ1emV4H2qj/IN84f1PcMc7tzn1N1iirTIW8";

fn key_pem() -> Vec<u8> {
    // PKCS #8 DER for an Ed25519 private key: a fixed prefix and the 32-byte seed.
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend(std::iter::repeat_n(7_u8, 32));
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n").into_bytes()
}

fn other_key_pem() -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend(std::iter::repeat_n(9_u8, 32));
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n").into_bytes()
}

async fn service(pool: PgPool) -> (Service, Verifier) {
    let signer = Signer::from_pem(&key_pem(), Duration::from_secs(15 * 60)).unwrap();
    let verifier = Verifier::from_public_key(signer.public_key()).unwrap();
    let service = Service::new(pool, signer, Duration::from_secs(24 * 60 * 60))
        .await
        .unwrap();
    (service, verifier)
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
        sqlx::query("CREATE EXTENSION IF NOT EXISTS citext SCHEMA public")
            .execute(&mut *connection)
            .await
            .expect("install citext");
        sqlx::raw_sql(
            r#"
            DO $$
            BEGIN
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'auth_app') THEN
                    CREATE ROLE auth_app;
                END IF;
            END
            $$;
            "#,
        )
        .execute(&mut *connection)
        .await
        .expect("install auth_app role");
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
            "micro_payments_auth_{prefix}_{}_{}",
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
        migrations::run(&pool, auth::MIGRATIONS)
            .await
            .expect("apply auth migrations");
        Some(Self { pool, admin, name })
    }

    async fn cleanup(self) {
        self.pool.close().await;
        let drop = format!(r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#, self.name);
        let _ = sqlx::query(&drop).execute(&self.admin).await;
        self.admin.close().await;
    }
}

#[test]
fn config_has_the_go_defaults() {
    let vars = BTreeMap::from([
        (
            "AUTH_DATABASE_URL".to_owned(),
            "postgres://localhost/auth".to_owned(),
        ),
        ("AUTH_PRIVATE_KEY_FILE".to_owned(), "key.pem".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let config = config::load(&mut env).unwrap();

    assert_eq!(config.env, "development");
    assert_eq!(config.http_addr, ":8082");
    assert_eq!(config.grpc_addr, ":9082");
    assert_eq!(config.internal_addr, ":9092");
    assert_eq!(config.access_ttl, Duration::from_secs(15 * 60));
    assert_eq!(config.refresh_ttl, Duration::from_secs(30 * 24 * 60 * 60));
    assert_eq!(config.db_max_conns, 10);
    assert_eq!(config.tls_dir, "secrets/tls/auth");
    assert_eq!(config.log_level, Level::INFO);
    assert_eq!(config.log_format, LogFormat::Text);
}

#[test]
fn config_reports_every_invalid_value() {
    let vars = BTreeMap::from([
        (
            "AUTH_DATABASE_URL".to_owned(),
            "postgres://localhost/auth".to_owned(),
        ),
        ("AUTH_PRIVATE_KEY_FILE".to_owned(), "key.pem".to_owned()),
        ("AUTH_DB_MAX_CONNS".to_owned(), "500".to_owned()),
        ("AUTH_ACCESS_TOKEN_TTL".to_owned(), "5s".to_owned()),
        ("AUTH_REFRESH_TOKEN_TTL".to_owned(), "1s".to_owned()),
        ("LOG_LEVEL".to_owned(), "verbose".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let error = match config::load(&mut env) {
        Ok(_) => panic!("the configuration should be refused"),
        Err(error) => error,
    };
    let message = error.to_string();
    for key in [
        "AUTH_DB_MAX_CONNS:",
        "AUTH_ACCESS_TOKEN_TTL:",
        "AUTH_REFRESH_TOKEN_TTL:",
        "LOG_LEVEL:",
    ] {
        assert!(message.contains(key), "{message:?} does not mention {key}");
    }
}

#[test]
fn production_defaults_to_json_logs() {
    let vars = BTreeMap::from([
        ("APP_ENV".to_owned(), "production".to_owned()),
        (
            "AUTH_DATABASE_URL".to_owned(),
            "postgres://localhost/auth".to_owned(),
        ),
        ("AUTH_PRIVATE_KEY_FILE".to_owned(), "key.pem".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let config = config::load(&mut env).unwrap();
    assert_eq!(config.log_format, LogFormat::Json);
}

#[tokio::test]
async fn argon2_hashes_verify_across_languages() {
    assert!(password::verify(PASSWORD, GO_HASH).await.unwrap());
    assert!(
        !password::verify("wrong horse battery staple", GO_HASH)
            .await
            .unwrap()
    );

    let hash = password::hash(PASSWORD).await.unwrap();
    assert!(
        hash.starts_with("$argon2id$v=19$m=65536,t=3,p=4$"),
        "{hash}"
    );
    assert!(password::verify(PASSWORD, &hash).await.unwrap());
    assert!(!password::verify("not it", &hash).await.unwrap());
}

#[test]
fn signer_tokens_verify_and_expired_tokens_are_refused() {
    let signer = Signer::from_pem(&key_pem(), Duration::from_secs(15 * 60)).unwrap();
    let verifier = Verifier::from_public_key(signer.public_key()).unwrap();
    let user = Uuid::new_v4();
    let now = Utc::now();

    let token = signer.issue(user, now, &["reviewer".to_owned()]).unwrap();
    let verified = verifier.verify(&token).unwrap();
    assert_eq!(verified.id, user);
    assert_eq!(verified.roles, ["reviewer"]);

    let expired = signer
        .issue(user, now - TimeDelta::minutes(20), &[])
        .unwrap();
    assert_eq!(verifier.verify(&expired).unwrap_err().status(), 401);

    let other_signer = Signer::from_pem(&other_key_pem(), Duration::from_secs(15 * 60)).unwrap();
    let foreign = other_signer.issue(user, now, &[]).unwrap();
    assert_eq!(verifier.verify(&foreign).unwrap_err().status(), 401);
}

#[test]
fn refresh_tokens_are_random_and_hashed() {
    let first = tokens::new_refresh_token();
    let second = tokens::new_refresh_token();
    assert_ne!(first, second);
    assert_eq!(first.len(), 43);
    assert_eq!(tokens::hash_token(&first).len(), 32);
    assert_ne!(tokens::hash_token(&first), tokens::hash_token(&second));
}

#[tokio::test]
async fn register_validates_the_email_and_password_length() {
    let Some(database) = TestSchema::new("validate").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, _) = service(database.pool.clone()).await;

    let error = service
        .register("not an email", "long enough password")
        .await
        .unwrap_err();
    assert_eq!(error.status(), 422);
    assert_eq!(error.code(), ErrorCode::InvalidInput.code());
    assert_eq!(
        error.fields().unwrap()["email"],
        "must be an email address, like alice@example.com"
    );

    let error = service
        .register("alice@example.com", "short")
        .await
        .unwrap_err();
    assert_eq!(
        error.fields().unwrap()["password"],
        "must be 12 to 128 characters long"
    );

    database.cleanup().await;
}

#[tokio::test]
async fn register_keeps_emails_unique_without_regard_to_case() {
    let Some(database) = TestSchema::new("unique").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, _) = service(database.pool.clone()).await;

    let user = service
        .register("Alice@Example.com", PASSWORD)
        .await
        .unwrap();
    assert_eq!(user.email, "Alice@Example.com");

    let error = service
        .register("alice@example.com", PASSWORD)
        .await
        .unwrap_err();
    assert_eq!(error.status(), 409);
    assert_eq!(error.code(), ErrorCode::Conflict.code());
    assert_eq!(error.message(), "conflict: email already registered");

    database.cleanup().await;
}

#[tokio::test]
async fn login_issues_a_verifiable_access_token() {
    let Some(database) = TestSchema::new("login").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, verifier) = service(database.pool.clone()).await;
    let user = service
        .register("alice@example.com", PASSWORD)
        .await
        .unwrap();

    let tokens = service.login("ALICE@example.com", PASSWORD).await.unwrap();
    assert_eq!(tokens.expires_in, Duration::from_secs(15 * 60));
    let verified = verifier.verify(&tokens.access).unwrap();
    assert_eq!(verified.id, user.id);
    assert!(verified.roles.is_empty());

    for (email, password) in [
        ("alice@example.com", "wrong horse battery staple"),
        ("nobody@example.com", PASSWORD),
    ] {
        let error = service.login(email, password).await.unwrap_err();
        assert_eq!(error.code(), invalid_credentials().code());
        assert_eq!(error.status(), 401);
    }

    database.cleanup().await;
}

#[tokio::test]
async fn refresh_rotates_tokens_and_logout_ends_the_family() {
    let Some(database) = TestSchema::new("refresh").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, _) = service(database.pool.clone()).await;
    service
        .register("alice@example.com", PASSWORD)
        .await
        .unwrap();

    let first = service.login("alice@example.com", PASSWORD).await.unwrap();
    let second = service.refresh(&first.refresh).await.unwrap();
    assert_ne!(second.refresh, first.refresh);
    let third = service.refresh(&second.refresh).await.unwrap();

    let reused = service.refresh(&first.refresh).await.unwrap_err();
    assert_eq!(reused.code(), invalid_refresh_token().code());

    service.logout(&third.refresh).await.unwrap();
    let after_logout = service.refresh(&third.refresh).await.unwrap_err();
    assert_eq!(after_logout.code(), invalid_refresh_token().code());

    database.cleanup().await;
}

#[tokio::test]
async fn reusing_a_retired_token_revokes_only_its_family() {
    let Some(database) = TestSchema::new("reuse").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, _) = service(database.pool.clone()).await;
    service
        .register("alice@example.com", PASSWORD)
        .await
        .unwrap();

    let stolen = service.login("alice@example.com", PASSWORD).await.unwrap();
    let laptop = service.login("alice@example.com", PASSWORD).await.unwrap();
    let current = service.refresh(&stolen.refresh).await.unwrap();

    let reused = service.refresh(&stolen.refresh).await.unwrap_err();
    assert_eq!(reused.code(), invalid_refresh_token().code());

    let current_after = service.refresh(&current.refresh).await.unwrap_err();
    assert_eq!(current_after.code(), invalid_refresh_token().code());

    assert!(service.refresh(&laptop.refresh).await.is_ok());

    database.cleanup().await;
}

#[tokio::test]
async fn roles_are_read_again_for_every_access_token() {
    let Some(database) = TestSchema::new("roles").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, verifier) = service(database.pool.clone()).await;
    let user = service
        .register("alice@example.com", PASSWORD)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET roles = ARRAY['reviewer'] WHERE id = $1")
        .bind(user.id)
        .execute(&database.pool)
        .await
        .unwrap();

    let tokens = service.login("alice@example.com", PASSWORD).await.unwrap();
    assert_eq!(verifier.verify(&tokens.access).unwrap().roles, ["reviewer"]);

    let refreshed = service.refresh(&tokens.refresh).await.unwrap();
    assert_eq!(
        verifier.verify(&refreshed.access).unwrap().roles,
        ["reviewer"]
    );

    database.cleanup().await;
}

#[tokio::test]
async fn the_http_api_matches_the_go_shapes() {
    let Some(database) = TestSchema::new("http").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, verifier) = service(database.pool.clone()).await;
    let rpc = MicroService::builder()
        .name("auth")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    auth::handler::auth_service::register(rpc.server(), service, verifier.clone()).unwrap();
    rpc.start().await.unwrap();
    let auth = AuthServiceClient::new(rpc.client().clone(), "auth");
    let app: Router = gateway::new(GatewayConfig {
        auth: Some(auth),
        verifier: Some(verifier),
        ..Default::default()
    });

    let register = app
        .clone()
        .oneshot(
            Request::post("/v1/auth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({"email": "alice@example.com", "password": PASSWORD})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(register.status(), StatusCode::CREATED);
    let body = register.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["email"], "alice@example.com");
    assert!(body["id"].is_string());
    assert!(body["created_at"].is_string());

    let login = app
        .clone()
        .oneshot(
            Request::post("/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({"email": "alice@example.com", "password": PASSWORD})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    assert_eq!(
        login.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let body = login.into_body().collect().await.unwrap().to_bytes();
    let tokens: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 900);
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    let refresh_token = tokens["refresh_token"].as_str().unwrap().to_owned();

    let me = app
        .clone()
        .oneshot(
            Request::get("/v1/auth/me")
                .header(header::AUTHORIZATION, format!("Bearer {access}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);

    let anonymous = app
        .clone()
        .oneshot(Request::get("/v1/auth/me").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        anonymous.headers().get(header::WWW_AUTHENTICATE).unwrap(),
        "Bearer"
    );

    let refresh = app
        .clone()
        .oneshot(
            Request::post("/v1/auth/refresh")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({"refresh_token": refresh_token}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refresh.status(), StatusCode::OK);
    let body = refresh.into_body().collect().await.unwrap().to_bytes();
    let rotated: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let rotated_refresh = rotated["refresh_token"].as_str().unwrap().to_owned();

    let logout = app
        .clone()
        .oneshot(
            Request::post("/v1/auth/logout")
                .header(header::AUTHORIZATION, format!("Bearer {access}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({"refresh_token": rotated_refresh}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);

    rpc.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn auth_service_serves_get_user_to_the_notification_client() {
    let Some(database) = TestSchema::new("rpc").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, verifier) = service(database.pool.clone()).await;
    let user = service.register("rpc@example.com", PASSWORD).await.unwrap();

    let registry = Arc::new(MemoryRegistry::new());
    let config = MicroConfig {
        server_address: "127.0.0.1:0".to_owned(),
        ..MicroConfig::default()
    };
    let mut rpc_config = config.clone();
    rpc_config.server_address = "127.0.0.1:0".to_owned();
    rpc_config.transport = "grpc".to_owned();
    let rpc = MicroService::builder()
        .name("auth")
        .version(env!("CARGO_PKG_VERSION"))
        .handle_signal(false)
        .registry(registry.clone())
        .transport(micro::grpc_server_transport(None))
        .from_config(rpc_config)
        .wrap_handler(micro::context_wrapper())
        .build()
        .unwrap();
    auth::handler::auth_service::register(rpc.server(), service, verifier).unwrap();
    rpc.start().await.unwrap();

    let client = AuthServiceClient::new(
        micro::grpc_client(
            &config,
            registry,
            micro::grpc_client_transport(None, None),
            Duration::from_secs(2),
        ),
        "auth",
    );
    let users = AuthRpcUsers::new(client);
    assert_eq!(users.email(user.id).await.unwrap(), "rpc@example.com");
    assert!(is_permanent(
        &users.email(Uuid::new_v4()).await.unwrap_err()
    ));

    rpc.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn dao_queries_cover_users_and_refresh_tokens() {
    let Some(database) = TestSchema::new("dao").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };

    let user = dao::create_user(
        &database.pool,
        CreateUserParams {
            email: "Alice@Example.com".to_owned(),
            password_hash: "argon2id-hash".to_owned(),
        },
    )
    .await
    .expect("create user");
    assert_eq!(user.email, "Alice@Example.com");
    assert_eq!(user.password_hash, "argon2id-hash");
    assert!(user.roles.is_empty());
    assert_eq!(
        dao::get_user(&database.pool, user.id)
            .await
            .expect("get user")
            .expect("the user exists")
            .id,
        user.id
    );
    assert_eq!(
        dao::get_user_by_email(&database.pool, "alice@example.com")
            .await
            .expect("case-insensitive email lookup")
            .expect("the user exists")
            .id,
        user.id
    );
    assert!(
        dao::get_user(&database.pool, Uuid::new_v4())
            .await
            .expect("missing user")
            .is_none()
    );

    let family_id = Uuid::new_v4();
    let first_hash = vec![1_u8; 32];
    let expires_at = Utc::now() + TimeDelta::hours(1);
    dao::create_refresh_token(
        &database.pool,
        CreateRefreshTokenParams {
            user_id: user.id,
            token_hash: first_hash.clone(),
            family_id,
            parent_id: None,
            expires_at,
        },
    )
    .await
    .expect("create first refresh token");
    let first = dao::get_refresh_token_for_update(&database.pool, &first_hash)
        .await
        .expect("lock first token")
        .expect("first token exists");
    assert!(first.rotated_at.is_none());

    let second_hash = vec![2_u8; 32];
    dao::create_refresh_token(
        &database.pool,
        CreateRefreshTokenParams {
            user_id: user.id,
            token_hash: second_hash.clone(),
            family_id,
            parent_id: Some(first.id),
            expires_at,
        },
    )
    .await
    .expect("create rotated token");
    dao::rotate_refresh_token(&database.pool, first.id)
        .await
        .expect("rotate token");
    assert!(
        dao::get_refresh_token_for_update(&database.pool, &first_hash)
            .await
            .expect("read rotated token")
            .expect("token exists")
            .rotated_at
            .is_some()
    );
    assert_eq!(
        dao::revoke_family_of(&database.pool, &second_hash)
            .await
            .expect("revoke family by token"),
        2
    );
    assert_eq!(
        dao::revoke_family(&database.pool, family_id)
            .await
            .expect("revoke already revoked family"),
        0
    );

    database.cleanup().await;
}

#[tokio::test]
async fn connect_rejects_zero_connections() {
    assert!(connect("postgres://localhost/auth", 0).await.is_err());
}

#[test]
fn roles_normalize_rejects_unknown_and_is_canonical() {
    use auth::domain::roles;

    let roles = roles::normalize(&[
        "reviewer".to_owned(),
        "admin".to_owned(),
        "reviewer".to_owned(),
    ])
    .unwrap();
    assert_eq!(roles, ["admin", "reviewer"]);

    let error = roles::normalize(&["ops".to_owned()]).unwrap_err();
    assert_eq!(error.status(), 422);
    assert!(
        error.fields().unwrap()["roles"].contains("ops"),
        "{:?}",
        error.fields()
    );
}

#[test]
fn auth_cursor_roundtrips_and_rejects_garbage() {
    use auth::domain::cursor;

    let at = Utc::now();
    let id = Uuid::new_v4();
    assert_eq!(cursor::decode(&cursor::encode(at, id)).unwrap(), (at, id));
    let error = cursor::decode("not-a-cursor").unwrap_err();
    assert_eq!(error.status(), 422);
    assert!(error.fields().unwrap().contains_key("cursor"));
}

#[test]
fn auth_audit_cursor_roundtrips_and_rejects_garbage() {
    use auth::domain::audit;

    let at = Utc::now();
    assert_eq!(audit::decode(&audit::encode(at, 42)).unwrap(), (at, 42));
    let error = audit::decode("not-a-cursor").unwrap_err();
    assert_eq!(error.status(), 422);
    assert!(error.fields().unwrap().contains_key("cursor"));
}

#[tokio::test]
async fn admin_role_management_lists_updates_and_audits() {
    let Some(database) = TestSchema::new("admin-roles").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, _) = service(database.pool.clone()).await;
    let admin = service
        .register("admin@example.com", PASSWORD)
        .await
        .unwrap();
    let alice = service
        .register("alice@example.com", PASSWORD)
        .await
        .unwrap();
    let bob = service.register("bob@example.com", PASSWORD).await.unwrap();

    assert!(!service.is_admin(admin.id).await.unwrap());
    let promoted = service
        .set_roles_by_email("admin@example.com", &["admin".to_owned()])
        .await
        .unwrap();
    assert_eq!(promoted.roles, ["admin"]);
    assert!(service.is_admin(admin.id).await.unwrap());

    let updated = service
        .set_roles(
            admin.id,
            alice.id,
            &[
                "reviewer".to_owned(),
                "admin".to_owned(),
                "reviewer".to_owned(),
            ],
        )
        .await
        .unwrap();
    assert_eq!(updated.id, alice.id);
    assert_eq!(updated.roles, ["admin", "reviewer"]);

    let admins = service.list_users("", "admin", None, 0).await.unwrap();
    assert_eq!(admins.users.len(), 2);
    let reviewers = service.list_users("", "reviewer", None, 0).await.unwrap();
    assert_eq!(reviewers.users.len(), 1);
    assert_eq!(reviewers.users[0].email, "alice@example.com");
    let no_roles = service.list_users("", "none", None, 0).await.unwrap();
    assert_eq!(no_roles.users.len(), 1);
    assert_eq!(no_roles.users[0].email, "bob@example.com");
    let bad_role_filter = service.list_users("", "ops", None, 0).await.unwrap_err();
    assert_eq!(bad_role_filter.status(), 422);
    assert!(bad_role_filter.fields().unwrap().contains_key("role"));

    use auth::domain::audit::Filter;

    let audit = service
        .list_audit(Filter::default(), None, 0)
        .await
        .unwrap();
    assert!(audit.entries.len() >= 2);
    assert_eq!(audit.entries[0].action, "user.roles.set");
    assert_eq!(audit.entries[0].actor, admin.id.to_string());
    assert_eq!(
        audit.entries[0].details["after"],
        serde_json::json!(["admin", "reviewer"])
    );
    let filtered = service
        .list_audit(
            Filter {
                query: "CLI".to_owned(),
                ..Default::default()
            },
            None,
            0,
        )
        .await
        .unwrap();
    assert_eq!(filtered.entries.len(), 1);
    assert_eq!(filtered.entries[0].actor, "cli");
    let by_action = service
        .list_audit(
            Filter {
                action: "user.roles.set".to_owned(),
                ..Default::default()
            },
            None,
            0,
        )
        .await
        .unwrap();
    assert!(by_action.entries.len() >= 2);
    let other_action = service
        .list_audit(
            Filter {
                action: "transfer.approve".to_owned(),
                ..Default::default()
            },
            None,
            0,
        )
        .await
        .unwrap();
    assert!(other_action.entries.is_empty());
    let at = audit.entries[0].at;
    let in_range = service
        .list_audit(
            Filter {
                from: Some(at - TimeDelta::hours(1)),
                to: Some(at + TimeDelta::hours(1)),
                ..Default::default()
            },
            None,
            0,
        )
        .await
        .unwrap();
    assert!(!in_range.entries.is_empty());
    let future = service
        .list_audit(
            Filter {
                from: Some(at + TimeDelta::hours(1)),
                ..Default::default()
            },
            None,
            0,
        )
        .await
        .unwrap();
    assert!(future.entries.is_empty());
    let bad_range = service
        .list_audit(
            Filter {
                from: Some(at + TimeDelta::hours(1)),
                to: Some(at),
                ..Default::default()
            },
            None,
            0,
        )
        .await
        .unwrap_err();
    assert_eq!(bad_range.status(), 422);
    assert!(bad_range.fields().unwrap().contains_key("to"));
    let first_audit = service
        .list_audit(Filter::default(), None, 1)
        .await
        .unwrap();
    assert_eq!(first_audit.entries.len(), 1);
    assert!(first_audit.next_cursor.is_some());
    let second_audit = service
        .list_audit(Filter::default(), first_audit.next_cursor.as_deref(), 1)
        .await
        .unwrap();
    assert_eq!(second_audit.entries.len(), 1);
    assert_ne!(first_audit.entries[0].id, second_audit.entries[0].id);
    let bad_audit_cursor = service
        .list_audit(Filter::default(), Some("nope"), 20)
        .await
        .unwrap_err();
    assert_eq!(bad_audit_cursor.status(), 422);
    assert!(bad_audit_cursor.fields().unwrap().contains_key("cursor"));
    let bad_audit_limit = service
        .list_audit(Filter::default(), None, 101)
        .await
        .unwrap_err();
    assert_eq!(bad_audit_limit.status(), 422);
    assert!(bad_audit_limit.fields().unwrap().contains_key("limit"));

    let (actor, action, target, details): (String, String, String, serde_json::Value) =
        sqlx::query_as(
            "SELECT actor, action, target, details FROM audit_log WHERE target = $1 ORDER BY id DESC LIMIT 1",
        )
        .bind(alice.id.to_string())
        .fetch_one(&database.pool)
        .await
        .unwrap();
    assert_eq!(actor, admin.id.to_string());
    assert_eq!(action, "user.roles.set");
    assert_eq!(target, alice.id.to_string());
    assert_eq!(details["before"], serde_json::json!([]));
    assert_eq!(details["after"], serde_json::json!(["admin", "reviewer"]));

    let self_change = service
        .set_roles(admin.id, admin.id, &["reviewer".to_owned()])
        .await
        .unwrap_err();
    assert_eq!(self_change.status(), 403);

    let unknown_role = service
        .set_roles(admin.id, alice.id, &["ops".to_owned()])
        .await
        .unwrap_err();
    assert_eq!(unknown_role.status(), 422);
    assert!(unknown_role.fields().unwrap().contains_key("roles"));

    let missing = service
        .set_roles(admin.id, Uuid::new_v4(), &["reviewer".to_owned()])
        .await
        .unwrap_err();
    assert_eq!(missing.status(), 404);

    let withdrawn = service.set_roles(admin.id, alice.id, &[]).await.unwrap();
    assert!(withdrawn.roles.is_empty());

    let first = service.list_users("", "", None, 1).await.unwrap();
    assert_eq!(first.users.len(), 1);
    assert!(first.next_cursor.is_some());
    let second = service
        .list_users("", "", first.next_cursor.as_deref(), 1)
        .await
        .unwrap();
    assert_eq!(second.users.len(), 1);
    assert_ne!(first.users[0].id, second.users[0].id);

    let found = service.list_users("ALICE", "", None, 0).await.unwrap();
    assert_eq!(found.users.len(), 1);
    assert_eq!(found.users[0].email, "alice@example.com");

    let bad_cursor = service
        .list_users("", "", Some("nope"), 20)
        .await
        .unwrap_err();
    assert_eq!(bad_cursor.status(), 422);
    assert!(bad_cursor.fields().unwrap().contains_key("cursor"));

    let bad_limit = service.list_users("", "", None, 101).await.unwrap_err();
    assert_eq!(bad_limit.status(), 422);
    assert!(bad_limit.fields().unwrap().contains_key("limit"));

    let bad_role_sql = sqlx::query("UPDATE users SET roles = ARRAY['ops'] WHERE id = $1")
        .bind(bob.id)
        .execute(&database.pool)
        .await;
    assert!(bad_role_sql.is_err());

    database.cleanup().await;
}

#[test]
fn cli_parses_set_roles() {
    use auth::cli::{SetRolesArgs, parse_set_roles};

    let parsed = parse_set_roles([
        "--set-roles".to_owned(),
        "alice@example.com".to_owned(),
        "reviewer,admin,reviewer".to_owned(),
    ])
    .expect("the flag is present")
    .expect("valid arguments");
    assert_eq!(
        parsed,
        SetRolesArgs {
            email: "alice@example.com".to_owned(),
            roles: vec!["admin".to_owned(), "reviewer".to_owned()],
        }
    );

    assert_eq!(parse_set_roles(Vec::<String>::new()), None);
    let missing = parse_set_roles(["--set-roles".to_owned()])
        .expect("the flag is present")
        .unwrap_err();
    assert!(missing.contains("usage"), "{missing}");
    let unknown = parse_set_roles([
        "--set-roles".to_owned(),
        "alice@example.com".to_owned(),
        "ops".to_owned(),
    ])
    .expect("the flag is present")
    .unwrap_err();
    assert!(unknown.contains("ops"), "{unknown}");
}

#[test]
fn auth_mtls_rules_limit_admin_rpcs() {
    let rules = auth::server::authorizer_rules();
    let peers = |endpoint: &str| {
        rules
            .iter()
            .find(|(name, _)| *name == endpoint)
            .map(|(_, peers)| *peers)
            .unwrap_or_else(|| panic!("no rule for {endpoint}"))
    };
    assert_eq!(peers("AuthService.ListUsers"), ["admin"]);
    assert_eq!(peers("AuthService.SetUserRoles"), ["admin"]);
    assert_eq!(peers("AuthService.ListAuditLog"), ["admin"]);
    for endpoint in [
        "AuthService.Login",
        "AuthService.Refresh",
        "AuthService.Logout",
        "AuthService.Me",
    ] {
        assert_eq!(peers(endpoint), ["gateway", "admin"], "{endpoint}");
    }
    assert_eq!(peers("AuthService.GetUser"), ["notification"]);
    assert_eq!(peers("AuthService"), ["gateway"]);
}

fn bearer_ctx(token: &str) -> rust_micro::Context {
    let mut ctx = rust_micro::Context::new(rust_micro::util::unique_id(""));
    ctx.set_value("Authorization", format!("Bearer {token}"));
    ctx
}

fn check<T: rpc::HasResult>(result: rust_micro::Result<T>) -> Result<T, AppError> {
    rpc::check(result)
}

#[tokio::test]
async fn admin_rpcs_require_current_admin_role() {
    let Some(database) = TestSchema::new("admin-rpc").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (service, verifier) = service(database.pool.clone()).await;
    let admin = service
        .register("admin@example.com", PASSWORD)
        .await
        .unwrap();
    let target = service
        .register("target@example.com", PASSWORD)
        .await
        .unwrap();
    service
        .set_roles_by_email("admin@example.com", &["admin".to_owned()])
        .await
        .unwrap();
    let admin_tokens = service.login("admin@example.com", PASSWORD).await.unwrap();
    let target_tokens = service.login("target@example.com", PASSWORD).await.unwrap();

    let registry = Arc::new(MemoryRegistry::new());
    let config = MicroConfig {
        server_address: "127.0.0.1:0".to_owned(),
        ..MicroConfig::default()
    };
    let mut rpc_config = config.clone();
    rpc_config.transport = "grpc".to_owned();
    let rpc = MicroService::builder()
        .name("auth")
        .version(env!("CARGO_PKG_VERSION"))
        .handle_signal(false)
        .registry(registry.clone())
        .transport(micro::grpc_server_transport(None))
        .from_config(rpc_config)
        .wrap_handler(micro::context_wrapper())
        .build()
        .unwrap();
    auth::handler::auth_service::register(rpc.server(), service.clone(), verifier).unwrap();
    rpc.start().await.unwrap();
    let client = AuthServiceClient::new(
        micro::grpc_client(
            &config,
            registry,
            micro::grpc_client_transport(None, None),
            Duration::from_secs(2),
        ),
        "auth",
    );
    let list = || payments_shared::proto::generated::auth::v1::ListUsersRequest {
        ..Default::default()
    };

    let denied = check(
        client
            .list_users(&bearer_ctx(&target_tokens.access), &list())
            .await,
    )
    .unwrap_err();
    assert_eq!(denied.status(), 403);
    assert_eq!(denied.code(), ErrorCode::Forbidden.code());

    let found = client
        .list_users(&bearer_ctx(&admin_tokens.access), &list())
        .await
        .unwrap();
    assert_eq!(found.users.len(), 2);

    let self_change = check(
        client
            .set_user_roles(
                &bearer_ctx(&admin_tokens.access),
                &payments_shared::proto::generated::auth::v1::SetUserRolesRequest {
                    user_id: admin.id.to_string(),
                    roles: vec!["reviewer".to_owned()],
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(self_change.status(), 403);
    assert_eq!(self_change.code(), ErrorCode::Forbidden.code());

    let updated = client
        .set_user_roles(
            &bearer_ctx(&admin_tokens.access),
            &payments_shared::proto::generated::auth::v1::SetUserRolesRequest {
                user_id: target.id.to_string(),
                roles: vec!["reviewer".to_owned()],
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.user.unwrap().roles, ["reviewer"]);
    let reviewer_only = client
        .list_users(
            &bearer_ctx(&admin_tokens.access),
            &payments_shared::proto::generated::auth::v1::ListUsersRequest {
                role: "reviewer".to_owned(),
                ..list()
            },
        )
        .await
        .unwrap();
    assert_eq!(reviewer_only.users.len(), 1);
    assert_eq!(reviewer_only.users[0].id, target.id.to_string());
    let bad_role = check(
        client
            .list_users(
                &bearer_ctx(&admin_tokens.access),
                &payments_shared::proto::generated::auth::v1::ListUsersRequest {
                    role: "ops".to_owned(),
                    ..list()
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(bad_role.status(), 422);
    assert_eq!(bad_role.code(), ErrorCode::InvalidInput.code());
    assert!(
        bad_role
            .fields()
            .is_some_and(|fields| fields.contains_key("role")),
        "{}",
        bad_role.message()
    );

    let audit_req = payments_shared::proto::generated::auth::v1::ListAuditLogRequest {
        ..Default::default()
    };
    let audit_denied = check(
        client
            .list_audit_log(&bearer_ctx(&target_tokens.access), &audit_req)
            .await,
    )
    .unwrap_err();
    assert_eq!(audit_denied.status(), 403);
    assert_eq!(audit_denied.code(), ErrorCode::Forbidden.code());
    let audit = client
        .list_audit_log(&bearer_ctx(&admin_tokens.access), &audit_req)
        .await
        .unwrap();
    assert!(!audit.entries.is_empty());
    assert_eq!(audit.entries[0].action, "user.roles.set");
    assert_eq!(audit.entries[0].actor, admin.id.to_string());
    let audit_details: serde_json::Value = serde_json::from_str(&audit.entries[0].details).unwrap();
    assert_eq!(audit_details["after"], serde_json::json!(["reviewer"]));
    let filtered_audit = client
        .list_audit_log(
            &bearer_ctx(&admin_tokens.access),
            &payments_shared::proto::generated::auth::v1::ListAuditLogRequest {
                action: "user.roles.set".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!filtered_audit.entries.is_empty());
    let empty_audit = client
        .list_audit_log(
            &bearer_ctx(&admin_tokens.access),
            &payments_shared::proto::generated::auth::v1::ListAuditLogRequest {
                action: "transfer.approve".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(empty_audit.entries.is_empty());

    service
        .set_roles_by_email("admin@example.com", &[])
        .await
        .unwrap();
    let revoked = check(
        client
            .list_users(&bearer_ctx(&admin_tokens.access), &list())
            .await,
    )
    .unwrap_err();
    assert_eq!(revoked.status(), 403);
    assert_eq!(revoked.code(), ErrorCode::Forbidden.code());
    let revoked_audit = check(
        client
            .list_audit_log(&bearer_ctx(&admin_tokens.access), &audit_req)
            .await,
    )
    .unwrap_err();
    assert_eq!(revoked_audit.status(), 403);
    assert_eq!(revoked_audit.code(), ErrorCode::Forbidden.code());

    rpc.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn admin_migration_grants_role_updates_and_read_only_audit_access() {
    let Some(database) = TestSchema::new("admin-grants").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let users = format!("{}.users", database.name);
    let audit = format!("{}.audit_log", database.name);
    let (role_update, email_update, audit_insert, audit_select, audit_update, audit_delete): (
        bool,
        bool,
        bool,
        bool,
        bool,
        bool,
    ) = sqlx::query_as(
        r#"
        SELECT
            has_column_privilege('auth_app', $1, 'roles', 'UPDATE'),
            has_column_privilege('auth_app', $1, 'email', 'UPDATE'),
            has_table_privilege('auth_app', $2, 'INSERT'),
            has_table_privilege('auth_app', $2, 'SELECT'),
            has_table_privilege('auth_app', $2, 'UPDATE'),
            has_table_privilege('auth_app', $2, 'DELETE')
        "#,
    )
    .bind(&users)
    .bind(&audit)
    .fetch_one(&database.pool)
    .await
    .unwrap();
    assert!(role_update, "auth_app may update users.roles");
    assert!(!email_update, "auth_app must not update other user columns");
    assert!(audit_insert, "auth_app may insert audit rows");
    assert!(
        audit_select,
        "auth_app may read audit rows for the admin API"
    );
    assert!(!audit_update, "audit rows stay append-only");
    assert!(!audit_delete, "audit rows stay append-only");
    database.cleanup().await;
}
