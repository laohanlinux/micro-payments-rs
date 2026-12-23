//! Notification service coverage: config, composition, cache, auth lookup,
//! SMTP, delivery state, dead letters, and JetStream consumption.

use std::{
    collections::{BTreeMap, VecDeque},
    str::FromStr as _,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_nats::jetstream::{self, stream::Config as StreamConfig};
use notification::{
    CachedUsers, Config, Message, Notifier, Sender, Smtp, Store, Users, compose, config,
    connect_nats, dao, is_permanent, money, permanent, transient,
};
use payments_shared::{
    db::migrations,
    events::{self, Event, transfer as transfer_events, wallet as wallet_events},
    money::Currency,
    platform::{config::Env, errors::AppError, micro, rpc},
    proto::generated::{
        auth::v1 as pb,
        services::{AuthServiceClient, AuthServiceService, register_auth_service},
    },
};
use rust_micro::{cmd::Config as MicroConfig, registry::memory::MemoryRegistry};
use serde_json::json;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::oneshot,
};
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
            "micro_payments_notify_{prefix}_{}_{}",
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
        migrations::run(&pool, notification::MIGRATIONS)
            .await
            .expect("apply notification migrations");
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
    let vars = BTreeMap::from([(
        "NOTIFICATION_DATABASE_URL".to_owned(),
        "postgres://localhost/notification".to_owned(),
    )]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let config: Config = config::load(&mut env).unwrap();
    assert_eq!(config.http_addr, ":8084");
    assert_eq!(config.db_max_conns, 10);
    assert_eq!(config.nats_url, "nats://localhost:4222");
    assert_eq!(config.smtp_addr, "localhost:1025");
    assert_eq!(config.tls_dir, "secrets/tls/notification");
    assert_eq!(config.shutdown_timeout, Duration::from_secs(10));
}

#[test]
fn config_reports_every_invalid_value() {
    let vars = BTreeMap::from([
        (
            "NOTIFICATION_DATABASE_URL".to_owned(),
            "postgres://localhost/notification".to_owned(),
        ),
        ("NOTIFICATION_DB_MAX_CONNS".to_owned(), "500".to_owned()),
        ("LOG_LEVEL".to_owned(), "verbose".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let error = match config::load(&mut env) {
        Ok(_) => panic!("the configuration should be refused"),
        Err(error) => error,
    };
    let message = error.to_string();
    for key in ["NOTIFICATION_DB_MAX_CONNS:", "LOG_LEVEL:"] {
        assert!(message.contains(key), "{message:?} misses {key}");
    }
}

// ---------- composition ----------

fn transfer_event(event_type: &str, failure_reason: &str) -> events::Envelope {
    transfer_event_in_currency(event_type, failure_reason, Currency::USD)
}

fn transfer_event_in_currency(
    event_type: &str,
    failure_reason: &str,
    currency: Currency,
) -> events::Envelope {
    Event::new(
        event_type,
        Uuid::new_v4(),
        transfer_events::Transfer {
            id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            from_wallet_id: Uuid::new_v4(),
            to_wallet_id: Uuid::new_v4(),
            amount: 1500,
            currency,
            state: "completed".to_owned(),
            failure_reason: failure_reason.to_owned(),
        },
    )
    .into_envelope()
    .unwrap()
}

#[test]
fn money_formats_with_the_currency_contract() {
    assert_eq!(money(1500, "USD").unwrap(), "15.00 USD");
    assert_eq!(money(5, "USD").unwrap(), "0.05 USD");
    assert_eq!(money(1500, "JPY").unwrap(), "1500 JPY");
    assert_eq!(money(1500, "KWD").unwrap(), "1.500 KWD");
    assert_eq!(money(0, "EUR").unwrap(), "0.00 EUR");
    assert!(money(1500, "CAD").is_err());
}

#[test]
fn compose_formats_zero_and_three_decimal_currencies() {
    for (currency, expected) in [
        (Currency::JPY, "You sent 1500 JPY"),
        (Currency::KWD, "You sent 1.500 KWD"),
    ] {
        let event = transfer_event_in_currency(transfer_events::COMPLETED, "", currency);
        let message = compose(&event).unwrap().unwrap();
        assert_eq!(message.subject, expected);
    }
}

#[test]
fn compose_writes_the_go_messages() {
    let completed = transfer_event(transfer_events::COMPLETED, "");
    let message = compose(&completed).unwrap().unwrap();
    assert_eq!(message.subject, "You sent 15.00 USD");
    assert_eq!(
        message.body,
        format!(
            "Your transfer went through. Transfer ID: {}",
            transfer_event_id(&completed)
        )
    );
    assert_eq!(message.event_id, completed.id);

    let review = transfer_event(transfer_events::REVIEW_REQUIRED, "");
    let message = compose(&review).unwrap().unwrap();
    assert_eq!(
        message.subject,
        "Your transfer of 15.00 USD is being reviewed"
    );
    assert_eq!(
        message.body,
        "The money is set aside while we check it. We'll email you when it's decided."
    );

    let failed = transfer_event(transfer_events::FAILED, "insufficient funds");
    let message = compose(&failed).unwrap().unwrap();
    assert_eq!(
        message.subject,
        "Your transfer of 15.00 USD didn't go through"
    );
    assert_eq!(
        message.body,
        "Reason: insufficient funds. Nothing left your wallet."
    );

    let recipient = Uuid::new_v4();
    let received = Event::new(
        wallet_events::TRANSFER_COMPLETED,
        Uuid::new_v4(),
        wallet_events::Transfer {
            transaction_id: Uuid::new_v4(),
            from: wallet_events::Wallet {
                id: Uuid::new_v4(),
                owner_id: Uuid::new_v4(),
                currency: Currency::USD,
            },
            to: wallet_events::Wallet {
                id: Uuid::new_v4(),
                owner_id: recipient,
                currency: Currency::USD,
            },
            amount: 1500,
        },
    )
    .into_envelope()
    .unwrap();
    let message = compose(&received).unwrap().unwrap();
    assert_eq!(message.user_id, recipient);
    assert_eq!(message.subject, "You received 15.00 USD");
    assert_eq!(message.body, "It's in your wallet, ready to spend.");

    let other = Event::new("wallet.deposit.completed.v1", Uuid::new_v4(), json!({}))
        .into_envelope()
        .unwrap();
    assert!(compose(&other).unwrap().is_none());

    let bad = Event::new(
        transfer_events::COMPLETED,
        Uuid::new_v4(),
        json!({"amount": "nope"}),
    )
    .into_envelope()
    .unwrap();
    let error = compose(&bad).unwrap_err();
    assert!(is_permanent(&error));
    assert!(
        error
            .to_string()
            .starts_with("decode transfer.completed.v1:")
    );
}

fn transfer_event_id(event: &events::Envelope) -> Uuid {
    event.data["id"].as_str().unwrap().parse().unwrap()
}

// ---------- users and cache ----------

struct FixedUsers {
    calls: AtomicUsize,
}

#[rust_micro::async_trait]
impl Users for FixedUsers {
    async fn email(&self, id: Uuid) -> Result<String, AppError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(format!("{id}@example.com"))
    }
}

#[tokio::test]
async fn cached_users_share_one_lookup_for_many_callers() {
    let inner = Arc::new(FixedUsers {
        calls: AtomicUsize::new(0),
    });
    let cache = Arc::new(CachedUsers::new(inner.clone(), Duration::from_secs(60)));
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();

    let mut tasks = Vec::new();
    for index in 0..100 {
        let cache = cache.clone();
        let id = if index % 2 == 0 { alice } else { bob };
        tasks.push(tokio::spawn(async move {
            let email = cache.email(id).await.unwrap();
            assert_eq!(email, format!("{id}@example.com"));
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }

    let before = inner.calls.load(Ordering::SeqCst);
    assert!((1..=2).contains(&before), "lookups reached auth: {before}");
    cache.email(alice).await.unwrap();
    cache.email(bob).await.unwrap();
    assert_eq!(inner.calls.load(Ordering::SeqCst), before);
}

// ---------- SMTP ----------

#[tokio::test]
async fn smtp_sends_the_go_email_format() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (data_tx, data_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read_half, mut writer) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        writer.write_all(b"220 test ESMTP\r\n").await.unwrap();
        writer.flush().await.unwrap();

        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("EHLO "), "{line:?}");
        writer.write_all(b"250-test\r\n250 OK\r\n").await.unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        assert!(
            line.starts_with("MAIL FROM:<no-reply@payments.example>"),
            "{line:?}"
        );
        writer.write_all(b"250 OK\r\n").await.unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("RCPT TO:<alice@example.com>"), "{line:?}");
        writer.write_all(b"250 OK\r\n").await.unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        assert_eq!(line, "DATA\r\n");
        writer.write_all(b"354 go\r\n").await.unwrap();

        let mut data = String::new();
        loop {
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            if line == ".\r\n" {
                break;
            }
            data.push_str(&line);
        }
        writer.write_all(b"250 queued\r\n").await.unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        assert_eq!(line, "QUIT\r\n");
        writer.write_all(b"221 bye\r\n").await.unwrap();
        writer.flush().await.unwrap();
        let _ = data_tx.send(data);
    });

    let event_id = Uuid::new_v4();
    let message = Message {
        event_id,
        user_id: Uuid::new_v4(),
        to: "alice@example.com".to_owned(),
        subject: "You sent 15.00 USD".to_owned(),
        body: "Your transfer went through.\n.leading dot".to_owned(),
    };
    Smtp::new(addr.to_string(), "no-reply@payments.example")
        .send(&message)
        .await
        .unwrap();
    let data = data_rx.await.unwrap();
    assert!(data.contains("From: Payments <no-reply@payments.example>\r\n"));
    assert!(data.contains("To: alice@example.com\r\n"));
    assert!(data.contains("Subject: You sent 15.00 USD\r\n"));
    assert!(data.contains(&format!("Message-ID: <{event_id}@payments.example>\r\n")));
    assert!(data.contains("Content-Type: text/plain; charset=utf-8\r\n\r\n"));
    assert!(data.contains("Your transfer went through.\r\n..leading dot\r\n"));
    server.await.unwrap();
}

#[tokio::test]
async fn smtp_5xx_replies_are_permanent() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read_half, mut writer) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        writer.write_all(b"220 test ESMTP\r\n").await.unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        writer.write_all(b"250 OK\r\n").await.unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        writer.write_all(b"250 OK\r\n").await.unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        writer
            .write_all(b"550 5.1.1 no such mailbox\r\n")
            .await
            .unwrap();
        writer.flush().await.unwrap();
    });
    let message = Message {
        event_id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        to: "nobody@example.com".to_owned(),
        subject: "hi".to_owned(),
        body: "body".to_owned(),
    };
    let error = Smtp::new(addr.to_string(), "no-reply@payments.example")
        .send(&message)
        .await
        .unwrap_err();
    assert!(is_permanent(&error), "{error}");
    assert!(error.to_string().contains("550"), "{error}");
    server.await.unwrap();
}

// ---------- delivery and notifier ----------

struct FakeSender {
    sent: Mutex<Vec<Message>>,
    fail: Mutex<VecDeque<AppError>>,
}

impl FakeSender {
    fn new(fail: Vec<AppError>) -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
            fail: Mutex::new(fail.into()),
        }
    }

    fn count(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    fn sent(&self) -> Vec<Message> {
        self.sent.lock().unwrap().clone()
    }
}

#[rust_micro::async_trait]
impl Sender for FakeSender {
    async fn send(&self, message: &Message) -> Result<(), AppError> {
        let next = self.fail.lock().unwrap().pop_front();
        if let Some(error) = next {
            return Err(error);
        }
        self.sent.lock().unwrap().push(message.clone());
        Ok(())
    }
}

struct FixedUsersForNotify;

#[rust_micro::async_trait]
impl Users for FixedUsersForNotify {
    async fn email(&self, id: Uuid) -> Result<String, AppError> {
        Ok(format!("{id}@example.com"))
    }
}

#[tokio::test]
async fn notify_sends_each_event_once() {
    let Some(database) = TestSchema::new("once").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let sender = Arc::new(FakeSender::new(vec![transient("smtp: connection refused")]));
    let notifier = Notifier::new(
        Store::new(database.pool.clone()),
        Arc::new(FixedUsersForNotify),
        sender.clone(),
    );
    let event = transfer_event(transfer_events::COMPLETED, "");

    assert!(notifier.notify(&event).await.is_err());
    for _ in 0..3 {
        notifier.notify(&event).await.unwrap();
    }
    assert_eq!(sender.count(), 1);
    let sent = sender.sent();
    assert_eq!(sent[0].subject, "You sent 15.00 USD");
    assert_eq!(sent[0].event_id, event.id);

    let missing_id: events::Envelope = serde_json::from_value(json!({
        "id": Uuid::nil(),
        "type": transfer_events::COMPLETED,
        "aggregate_id": Uuid::new_v4(),
        "occurred_at": "2026-12-17T00:00:00Z",
        "data": {}
    }))
    .unwrap();
    let error = notifier
        .process(&serde_json::to_vec(&missing_id).unwrap())
        .await
        .unwrap_err();
    assert!(is_permanent(&error));
    let error = notifier.process(b"not json").await.unwrap_err();
    assert!(is_permanent(&error));

    database.cleanup().await;
}

// ---------- JetStream consumption ----------

fn nats_url() -> Option<String> {
    std::env::var("MICRO_PAYMENTS_TEST_NATS_URL").ok()
}

async fn publish(jetstream: &jetstream::Context, subject: &str, event: &events::Envelope) {
    let payload = serde_json::to_vec(event).unwrap().into();
    let ack = jetstream
        .publish(subject.to_owned(), payload)
        .await
        .unwrap();
    ack.await.unwrap();
}

async fn wait_for(condition: impl Fn() -> bool) {
    for _ in 0..500 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition was not met in time");
}

#[tokio::test]
async fn consume_retries_and_dead_letters_like_go() {
    let Some(url) = nats_url() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_NATS_URL is not set");
        return;
    };
    let Some(database) = TestSchema::new("consume").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let client = connect_nats(&url, "notification-test").await.unwrap();
    let jetstream = jetstream::new(client);
    let stream_name = format!("TEST_{}", Uuid::new_v4().simple());
    jetstream
        .create_stream(StreamConfig {
            name: stream_name.clone(),
            subjects: vec![stream_name.clone()],
            storage: async_nats::jetstream::stream::StorageType::Memory,
            ..Default::default()
        })
        .await
        .unwrap();

    let sender = Arc::new(FakeSender::new(vec![
        transient("smtp: connection refused"),
        transient("smtp: connection refused"),
        transient("smtp: connection refused"),
    ]));
    let mut notifier = Notifier::new(
        Store::new(database.pool.clone()),
        Arc::new(FixedUsersForNotify),
        sender.clone(),
    );
    notifier.backoff = Duration::from_millis(1);
    let handle = notifier
        .consume(&jetstream, &stream_name, &[stream_name.as_str()])
        .await
        .unwrap();
    let event = transfer_event(transfer_events::COMPLETED, "");
    publish(&jetstream, &stream_name, &event).await;
    wait_for(|| sender.count() > 0).await;
    assert_eq!(sender.count(), 1);
    assert!(notifier.store.dead_letters().await.unwrap().is_empty());
    handle.stop().await;

    // Permanent failures dead-letter at once; replay sends them once fixed.
    let permanent_sender = Arc::new(FakeSender::new(vec![permanent("550 no such mailbox")]));
    let mut notifier = Notifier::new(
        Store::new(database.pool.clone()),
        Arc::new(FixedUsersForNotify),
        permanent_sender.clone(),
    );
    notifier.backoff = Duration::from_millis(1);
    let handle = notifier
        .consume(&jetstream, &stream_name, &[stream_name.as_str()])
        .await
        .unwrap();
    let event = transfer_event(transfer_events::COMPLETED, "");
    publish(&jetstream, &stream_name, &event).await;
    let mut letters = Vec::new();
    for _ in 0..500 {
        letters = notifier.store.dead_letters().await.unwrap();
        if !letters.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0].deliveries, 1);
    let replayed = notifier.replay().await.unwrap();
    assert_eq!(replayed, 1);
    assert_eq!(permanent_sender.count(), 1);
    assert!(notifier.store.dead_letters().await.unwrap().is_empty());
    handle.stop().await;

    database.cleanup().await;
}

#[tokio::test]
async fn consume_recovers_after_its_consumer_is_deleted() {
    let Some(url) = nats_url() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_NATS_URL is not set");
        return;
    };
    let Some(database) = TestSchema::new("consume-recover").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let client = connect_nats(&url, "notification-recover-test")
        .await
        .unwrap();
    let jetstream = jetstream::new(client);
    let stream_name = format!("TEST_{}", Uuid::new_v4().simple());
    jetstream
        .create_stream(StreamConfig {
            name: stream_name.clone(),
            subjects: vec![stream_name.clone()],
            storage: async_nats::jetstream::stream::StorageType::Memory,
            ..Default::default()
        })
        .await
        .unwrap();

    let sender = Arc::new(FakeSender::new(Vec::new()));
    let notifier = Notifier::new(
        Store::new(database.pool.clone()),
        Arc::new(FixedUsersForNotify),
        sender.clone(),
    );
    let handle = notifier
        .consume(&jetstream, &stream_name, &[stream_name.as_str()])
        .await
        .unwrap();

    let stream = jetstream.get_stream(&stream_name).await.unwrap();
    assert_eq!(
        stream
            .consumer_info("notification")
            .await
            .unwrap()
            .config
            .max_deliver,
        -1
    );

    let first = transfer_event(transfer_events::COMPLETED, "");
    publish(&jetstream, &stream_name, &first).await;
    wait_for(|| sender.count() == 1).await;

    stream.delete_consumer("notification").await.unwrap();
    for _ in 0..500 {
        if stream.consumer_info("notification").await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        stream.consumer_info("notification").await.is_ok(),
        "consumer was not recreated"
    );

    let second = transfer_event(transfer_events::COMPLETED, "");
    publish(&jetstream, &stream_name, &second).await;
    wait_for(|| sender.count() == 2).await;

    handle.stop().await;
    database.cleanup().await;
}

// ---------- auth RPC lookup ----------

struct FakeAuth {
    known: Uuid,
    missing: Uuid,
}

#[rust_micro::async_trait]
impl AuthServiceService for FakeAuth {
    async fn register(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::RegisterRequest,
    ) -> rust_micro::Result<pb::RegisterResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn login(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::LoginRequest,
    ) -> rust_micro::Result<pb::LoginResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn refresh(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::RefreshRequest,
    ) -> rust_micro::Result<pb::RefreshResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn logout(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::LogoutRequest,
    ) -> rust_micro::Result<pb::LogoutResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn me(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::MeRequest,
    ) -> rust_micro::Result<pb::MeResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn get_user(
        &self,
        _ctx: rust_micro::Context,
        request: pb::GetUserRequest,
    ) -> rust_micro::Result<pb::GetUserResponse> {
        match Uuid::parse_str(&request.id) {
            Ok(id) if id == self.known => Ok(pb::GetUserResponse {
                user: Some(pb::User {
                    id: id.to_string(),
                    email: "alice@example.com".to_owned(),
                    created_at: None,
                }),
                result: None,
            }),
            Ok(id) if id == self.missing => rpc::finish(Err(AppError::not_found()), "auth"),
            _ => rpc::finish(
                Err(AppError::internal(std::io::Error::other("broken"))),
                "auth",
            ),
        }
    }

    async fn list_users(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::ListUsersRequest,
    ) -> rust_micro::Result<pb::ListUsersResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn set_user_roles(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::SetUserRolesRequest,
    ) -> rust_micro::Result<pb::SetUserRolesResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }

    async fn list_audit_log(
        &self,
        _ctx: rust_micro::Context,
        _request: pb::ListAuditLogRequest,
    ) -> rust_micro::Result<pb::ListAuditLogResponse> {
        Err(micro::app_error(
            AppError::internal(std::io::Error::other("unused")),
            "auth",
        ))
    }
}

#[tokio::test]
async fn auth_rpc_users_calls_the_registered_auth_service() {
    use notification::{AuthRpcUsers, Users as _};

    let known = Uuid::from_u128(1);
    let missing = Uuid::from_u128(2);
    let broken = Uuid::from_u128(3);
    let registry = Arc::new(MemoryRegistry::new());
    let config = MicroConfig {
        server_address: "127.0.0.1:0".to_owned(),
        ..MicroConfig::default()
    };
    let mut rpc_config = config.clone();
    rpc_config.transport = "grpc".to_owned();
    let service = rust_micro::service::Service::builder()
        .name("auth")
        .version("1.0.0")
        .handle_signal(false)
        .registry(registry.clone())
        .transport(micro::grpc_server_transport(None))
        .from_config(rpc_config)
        .wrap_handler(micro::context_wrapper())
        .build()
        .unwrap();
    register_auth_service(service.server(), Arc::new(FakeAuth { known, missing })).unwrap();
    service.start().await.unwrap();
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

    assert_eq!(users.email(known).await.unwrap(), "alice@example.com");
    assert!(is_permanent(&users.email(missing).await.unwrap_err()));
    assert!(!is_permanent(&users.email(broken).await.unwrap_err()));
    service.stop().await.unwrap();
}

// ---------- DAO ----------

#[tokio::test]
async fn notification_queries_are_idempotent_and_replay_dead_letters() {
    let Some(database) = TestSchema::new("dao").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };

    let params = dao::InsertNotificationParams {
        event_id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        recipient: "alice@example.com".to_owned(),
        subject: "Transfer completed".to_owned(),
    };
    assert_eq!(
        dao::insert_notification(&database.pool, params.clone())
            .await
            .expect("insert notification"),
        1
    );
    assert_eq!(
        dao::insert_notification(&database.pool, params)
            .await
            .expect("duplicate notification"),
        0
    );

    let letter = dao::InsertDeadLetterParams {
        stream: "ORDERS".to_owned(),
        seq: 7,
        subject: "orders.7".to_owned(),
        payload: vec![0, 1, 255],
        error: "boom".to_owned(),
        deliveries: 3,
    };
    dao::insert_dead_letter(&database.pool, letter.clone())
        .await
        .expect("insert dead letter");
    dao::insert_dead_letter(&database.pool, letter)
        .await
        .expect("duplicate dead letter is ignored");

    let letters = dao::list_dead_letters(&database.pool)
        .await
        .expect("list dead letters");
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0].stream, "ORDERS");
    assert_eq!(letters[0].seq, 7);
    assert_eq!(letters[0].payload, vec![0, 1, 255]);
    assert_eq!(letters[0].deliveries, 3);
    assert!(letters[0].replayed_at.is_none());

    dao::mark_replayed(
        &database.pool,
        dao::MarkReplayedParams {
            stream: "ORDERS".to_owned(),
            seq: 7,
        },
    )
    .await
    .expect("mark replayed");
    assert!(
        dao::list_dead_letters(&database.pool)
            .await
            .expect("list pending dead letters")
            .is_empty()
    );
    database.cleanup().await;
}
