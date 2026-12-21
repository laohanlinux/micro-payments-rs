//! Transfer service coverage: config, state machine, risk rules, velocity,
//! saga orchestration, review, audit, gRPC handlers, and DAO queries.

mod common;
use common::Signer;

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    str::FromStr as _,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use chrono::Utc;
use payments_shared::{
    db::migrations,
    money::provider::Static,
    platform::{
        authn::Verifier,
        config::Env,
        errors::{AppError, ErrorCode},
        idempotency::REPLAYED_HEADER,
        rpc,
    },
};
use rust_micro::{
    Context, broker::memory::MemoryBroker, cmd::Config as MicroConfig,
    registry::memory::MemoryRegistry, service::Service as MicroService,
    transport::memory::MemoryTransport,
};
use serde_json::json;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use transfer::{
    self,
    config::{self, LogFormat},
    dao::{
        AdvanceTransferParams, ClaimTransfersParams, CreateTransferParams, GetTransferByKeyParams,
        InsertDecisionParams, InsertOutboxEventParams, InsertStepParams, PaidBeforeParams,
        RetryTransferParams,
    },
    domain::{
        Assessment, Decision, Engine, Limits, Orchestrator, Recent, RiskScreener, Screener,
        Signals, State, Step, Store, Transfer, Velocity, Verdict,
        model::{rejection, rejection_reason, stale},
        risk,
        state::{Action, TRANSITIONS},
        wallet::{Wallet, WalletDetails, WalletInfo},
    },
    handler::{TransferServiceClient, pb},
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
        sqlx::raw_sql(
            r#"
            DO $$
            BEGIN
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'transfer_app') THEN
                    CREATE ROLE transfer_app;
                END IF;
            END
            $$;
            "#,
        )
        .execute(&mut *connection)
        .await
        .expect("install transfer_app role");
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
            "micro_payments_transfer_{prefix}_{}_{}",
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
        migrations::run(&pool, transfer::MIGRATIONS)
            .await
            .expect("apply transfer migrations");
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
            "TRANSFER_DATABASE_URL".to_owned(),
            "postgres://localhost/transfer".to_owned(),
        ),
        (
            "TRANSFER_AUTH_PUBLIC_KEY_FILE".to_owned(),
            "key.pem".to_owned(),
        ),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let config = config::load(&mut env).unwrap();
    assert_eq!(config.http_addr, ":8083");
    assert_eq!(config.grpc_addr, ":9083");
    assert_eq!(config.internal_addr, ":9093");
    assert_eq!(config.db_max_conns, 10);
    assert_eq!(config.wallet_addr, "dns:///localhost:9081");
    assert_eq!(config.nats_url, "nats://localhost:4222");
    assert_eq!(config.nats_replicas, 1);
    assert_eq!(config.redis_url, "redis://localhost:6379/0");
    assert_eq!(config.review_timeout, Duration::from_secs(24 * 60 * 60));
    assert_eq!(config.risk, Limits::default());
    assert_eq!(config.log_format, LogFormat::Text);
}

#[test]
fn config_reports_every_invalid_value() {
    let vars = BTreeMap::from([
        (
            "TRANSFER_DATABASE_URL".to_owned(),
            "postgres://localhost/transfer".to_owned(),
        ),
        (
            "TRANSFER_AUTH_PUBLIC_KEY_FILE".to_owned(),
            "key.pem".to_owned(),
        ),
        ("TRANSFER_DB_MAX_CONNS".to_owned(), "500".to_owned()),
        ("TRANSFER_NATS_REPLICAS".to_owned(), "9".to_owned()),
        ("TRANSFER_RISK_COUNT_WINDOW".to_owned(), "48h".to_owned()),
        ("LOG_LEVEL".to_owned(), "verbose".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let error = match config::load(&mut env) {
        Ok(_) => panic!("the configuration should be refused"),
        Err(error) => error,
    };
    let message = error.to_string();
    for key in [
        "TRANSFER_DB_MAX_CONNS:",
        "TRANSFER_NATS_REPLICAS:",
        "TRANSFER_RISK_COUNT_WINDOW:",
        "LOG_LEVEL:",
    ] {
        assert!(message.contains(key), "{message:?} misses {key}");
    }
}

// ---------- state machine ----------

#[test]
fn transitions_match_the_go_saga() {
    let cases = [
        (State::Pending, State::FundsHeld, true),
        (State::Pending, State::Failed, true),
        (State::Pending, State::Completed, false),
        (State::Pending, State::InReview, true),
        (State::InReview, State::FundsHeld, true),
        (State::InReview, State::Compensating, true),
        (State::InReview, State::Completed, false),
        (State::FundsHeld, State::Completed, true),
        (State::FundsHeld, State::Compensating, true),
        (State::FundsHeld, State::Failed, false),
        (State::Compensating, State::Reversed, true),
        (State::Compensating, State::Completed, false),
        (State::Completed, State::Reversed, false),
        (State::Failed, State::Pending, false),
    ];
    for (from, to, expected) in cases {
        assert_eq!(from.can_become(to), expected, "{from} -> {to}");
    }
    assert!(State::Completed.is_final());
    assert!(State::Failed.is_final());
    assert!(State::Reversed.is_final());
    assert!(!State::Pending.is_final());
}

#[test]
fn transition_table_maps_every_live_state_to_its_action_and_targets() {
    let expected = [
        (
            State::Pending,
            "hold",
            Action::Hold,
            Some(State::FundsHeld),
            Some(State::InReview),
            Some(State::Failed),
        ),
        (
            State::InReview,
            "review",
            Action::TimedOut,
            Some(State::FundsHeld),
            None,
            Some(State::Compensating),
        ),
        (
            State::FundsHeld,
            "capture",
            Action::Capture,
            Some(State::Completed),
            None,
            Some(State::Compensating),
        ),
        (
            State::Compensating,
            "release",
            Action::Release,
            Some(State::Reversed),
            None,
            None,
        ),
    ];

    assert_eq!(TRANSITIONS.len(), expected.len());
    for (index, row) in TRANSITIONS.iter().enumerate() {
        assert!(
            TRANSITIONS[..index]
                .iter()
                .all(|earlier| earlier.from != row.from),
            "{} has more than one row",
            row.from
        );
    }
    for (state, name, action, next, review, rejected) in expected {
        let transition = state.transition().expect("live state has a row");
        assert_eq!(transition.from, state);
        assert_eq!(transition.name, name, "{state}");
        assert_eq!(transition.action, action, "{state}");
        assert_eq!(transition.next, next, "{state}");
        assert_eq!(transition.review, review, "{state}");
        assert_eq!(transition.rejected, rejected, "{state}");
        assert!(!state.is_final(), "{state}");
    }
    for state in [State::Completed, State::Failed, State::Reversed] {
        assert!(state.transition().is_none(), "{state}");
        assert!(state.is_final(), "{state}");
        assert!(!state.can_become(state), "{state}");
    }
}

// ---------- risk engine ----------

type SignalCase = (&'static str, Box<dyn Fn(&mut Signals)>, &'static str);

#[test]
fn risk_engine_matches_the_go_rules() {
    let engine = Engine::new(risk::rules(Limits {
        max_count: 5,
        max_amount: 200_000,
        review_above: 100_000,
        first_time_above: 25_000,
        new_wallet_age: Duration::from_secs(24 * 60 * 60),
        ..Limits::default()
    }));
    let base = Signals {
        amount: 1500,
        recent: Recent {
            count: 1,
            amount: 1500,
        },
        recent_unknown: false,
        receiver_frozen: false,
        receiver_age: Duration::from_secs(365 * 24 * 60 * 60),
        paid_before: true,
    };
    let cases: Vec<SignalCase> = vec![
        ("ordinary", Box::new(|_| {}), "allow"),
        (
            "receiver frozen",
            Box::new(|s| s.receiver_frozen = true),
            "deny receiver_frozen",
        ),
        (
            "fifth in ten minutes",
            Box::new(|s| s.recent.count = 5),
            "allow",
        ),
        (
            "sixth in ten minutes",
            Box::new(|s| s.recent.count = 6),
            "deny velocity_count",
        ),
        (
            "$2,000.01 today",
            Box::new(|s| s.recent.amount = 200_001),
            "review velocity_amount",
        ),
        (
            "redis down",
            Box::new(|s| s.recent_unknown = true),
            "review velocity_unknown",
        ),
        (
            "$1,000",
            Box::new(|s| s.amount = 100_000),
            "review large_amount",
        ),
        ("$999.99", Box::new(|s| s.amount = 99_999), "allow"),
        (
            "$300 to a new wallet",
            Box::new(|s| {
                s.amount = 30_000;
                s.receiver_age = Duration::from_secs(3600);
            }),
            "review new_wallet",
        ),
        (
            "$15 to a new wallet",
            Box::new(|s| s.receiver_age = Duration::from_secs(3600)),
            "allow",
        ),
        (
            "$300 to someone new",
            Box::new(|s| {
                s.amount = 30_000;
                s.paid_before = false;
            }),
            "review new_recipient",
        ),
        (
            "deny wins, reasons kept",
            Box::new(|s| {
                s.receiver_frozen = true;
                s.amount = 150_000;
            }),
            "deny receiver_frozen large_amount",
        ),
    ];
    for (name, change, want) in cases {
        let mut signals = base.clone();
        change(&mut signals);
        let assessment = engine.evaluate(&signals);
        let mut got = vec![assessment.decision.to_string()];
        got.extend(assessment.reasons);
        assert_eq!(got.join(" "), want, "{name}");
    }
}

// ---------- screener ----------

fn screener_with_rates(json: &str) -> RiskScreener {
    RiskScreener::new(
        Engine::new(Vec::new()),
        None,
        None,
        None,
        Arc::new(Static::from_json(json).unwrap()),
    )
}

#[tokio::test]
async fn screener_rejects_unsupported_currency_and_missing_minor_units() {
    let transfer = Transfer {
        id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        from: Uuid::new_v4(),
        to: Uuid::new_v4(),
        amount: 100,
        currency: "CHF".to_owned(),
        state: State::Pending,
        failure_reason: String::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        attempts: 0,
        version: 1,
        trace_context: json!({}),
    };
    let error = screener_with_rates("{}")
        .screen(&transfer)
        .await
        .unwrap_err();
    assert_eq!(rejection_reason(&error), Some("unsupported_currency"));

    let error = screener_with_rates(r#"{"CHF/USD":"1"}"#)
        .screen(&transfer)
        .await
        .unwrap_err();
    assert_eq!(rejection_reason(&error), Some("unsupported_currency"));
}

// ---------- velocity ----------

#[tokio::test]
async fn velocity_counts_once_per_transfer_and_is_atomic() {
    let Some(url) = std::env::var("MICRO_PAYMENTS_TEST_REDIS_URL").ok() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_REDIS_URL is not set");
        return;
    };
    let velocity = Velocity::connect(&url, Duration::from_millis(300), Duration::from_secs(3600))
        .await
        .unwrap();
    let user = Uuid::new_v4();
    let retried = Uuid::new_v4();
    assert_eq!(
        velocity.record(user, Uuid::new_v4(), 1500).await.unwrap(),
        Recent {
            count: 1,
            amount: 1500
        }
    );
    assert_eq!(
        velocity.record(user, retried, 2500).await.unwrap(),
        Recent {
            count: 2,
            amount: 4000
        }
    );
    assert_eq!(
        velocity.record(user, retried, 2500).await.unwrap(),
        Recent {
            count: 2,
            amount: 4000
        }
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        velocity.record(user, Uuid::new_v4(), 1000).await.unwrap(),
        Recent {
            count: 1,
            amount: 5000
        }
    );
    let other = velocity
        .record(Uuid::new_v4(), Uuid::new_v4(), 700)
        .await
        .unwrap();
    assert_eq!(other.count, 1);

    // Fifty concurrent transfers: each sees a distinct count from 1 to 50.
    let atomic_velocity =
        Velocity::connect(&url, Duration::from_secs(3600), Duration::from_secs(3600))
            .await
            .unwrap();
    let user = Uuid::new_v4();
    let counts = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = Vec::new();
    for _ in 0..50 {
        let velocity = atomic_velocity.clone();
        let counts = counts.clone();
        tasks.push(tokio::spawn(async move {
            let recent = velocity.record(user, Uuid::new_v4(), 100).await.unwrap();
            counts.lock().unwrap().push(recent.count);
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    let mut counts = counts.lock().unwrap().clone();
    counts.sort();
    assert_eq!(counts, (1..=50).collect::<Vec<_>>());
}

// ---------- saga ----------

type SagaCase = (
    &'static str,
    HashMap<String, Vec<AppError>>,
    State,
    &'static str,
    Option<&'static str>,
);

struct FakeWalletState {
    holds: HashMap<Uuid, String>,
    calls: HashMap<String, i32>,
    fail: HashMap<String, VecDeque<AppError>>,
}

struct FakeWallet {
    state: Mutex<FakeWalletState>,
}

impl FakeWallet {
    fn new(fail: HashMap<String, Vec<AppError>>) -> Self {
        Self {
            state: Mutex::new(FakeWalletState {
                holds: HashMap::new(),
                calls: HashMap::new(),
                fail: fail
                    .into_iter()
                    .map(|(name, errors)| (name, errors.into()))
                    .collect(),
            }),
        }
    }

    fn step(&self, name: &str, id: Uuid, from: &str, to: &str) -> Result<(), AppError> {
        let mut state = self.state.lock().unwrap();
        *state.calls.entry(name.to_owned()).or_default() += 1;
        if let Some(errors) = state.fail.get_mut(name)
            && let Some(error) = errors.pop_front()
        {
            return Err(error);
        }
        let current = state.holds.get(&id).cloned().unwrap_or_default();
        if current == to {
            Ok(())
        } else if current == from {
            state.holds.insert(id, to.to_owned());
            Ok(())
        } else {
            Err(AppError::internal(std::io::Error::other(format!(
                "hold {id} is {current:?}, it can't become {to}"
            ))))
        }
    }

    fn hold_state(&self, id: Uuid) -> Option<String> {
        self.state.lock().unwrap().holds.get(&id).cloned()
    }

    fn calls(&self, name: &str) -> i32 {
        self.state
            .lock()
            .unwrap()
            .calls
            .get(name)
            .copied()
            .unwrap_or(0)
    }
}

#[rust_micro::async_trait]
impl Wallet for FakeWallet {
    async fn hold(&self, transfer: &Transfer) -> Result<(), AppError> {
        self.step("hold", transfer.id, "", "held")
    }

    async fn capture(&self, transfer: &Transfer) -> Result<(), AppError> {
        self.step("capture", transfer.id, "held", "captured")
    }

    async fn release(&self, transfer: &Transfer) -> Result<(), AppError> {
        self.step("release", transfer.id, "held", "released")
    }
}

struct SagaTest {
    orchestrator: Arc<Orchestrator>,
    store: Store,
    wallet: Arc<FakeWallet>,
    risk: Arc<Mutex<Decision>>,
}

struct FixedRisk(Arc<Mutex<Decision>>);

#[rust_micro::async_trait]
impl Screener for FixedRisk {
    async fn screen(&self, _transfer: &Transfer) -> Result<Assessment, AppError> {
        Ok(Assessment {
            decision: *self.0.lock().unwrap(),
            reasons: Vec::new(),
        })
    }
}

impl SagaTest {
    fn new(pool: PgPool, fail: HashMap<String, Vec<AppError>>) -> Self {
        let store = Store::new(pool.clone());
        let wallet = Arc::new(FakeWallet::new(fail));
        let risk = Arc::new(Mutex::new(Decision::Allow));
        let screener = Arc::new(FixedRisk(risk.clone()));
        let mut orchestrator = Orchestrator::new(store.clone(), wallet.clone(), screener);
        orchestrator.backoff = Duration::from_millis(1);
        Self {
            orchestrator: Arc::new(orchestrator),
            store,
            wallet,
            risk,
        }
    }

    async fn create(&self) -> Transfer {
        let (transfer, _) = self
            .store
            .create(CreateTransferParams {
                user_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4().to_string(),
                from_wallet_id: Uuid::new_v4(),
                to_wallet_id: Uuid::new_v4(),
                amount: 1500,
                currency: "USD".to_owned(),
                trace_context: json!({}),
            })
            .await
            .unwrap();
        transfer
    }

    async fn finish(&self, id: Uuid) -> Transfer {
        for _ in 0..100 {
            self.orchestrator.run_once().await.unwrap();
            let transfer = self.store.get(id).await.unwrap();
            if transfer.state.is_final() {
                return transfer;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("transfer {id} never finished");
    }
}

#[tokio::test]
async fn saga_completes_rejects_and_recovers() {
    let Some(database) = TestSchema::new("saga").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let rejected = |reason: &str| rejection(reason);
    let down = || AppError::new(ErrorCode::Unavailable, "wallet unavailable");

    let cases: Vec<SagaCase> = vec![
        (
            "completes",
            HashMap::new(),
            State::Completed,
            "",
            Some("captured"),
        ),
        (
            "insufficient funds",
            HashMap::from([("hold".to_owned(), vec![rejected("insufficient_funds")])]),
            State::Failed,
            "insufficient_funds",
            None,
        ),
        (
            "receiver frozen",
            HashMap::from([("capture".to_owned(), vec![rejected("wallet_frozen")])]),
            State::Reversed,
            "wallet_frozen",
            Some("released"),
        ),
        (
            "wallet down for a while",
            HashMap::from([
                ("hold".to_owned(), vec![down(), down()]),
                ("capture".to_owned(), vec![down()]),
            ]),
            State::Completed,
            "",
            Some("captured"),
        ),
    ];
    for (name, fail, state, reason, hold) in cases {
        let test = SagaTest::new(database.pool.clone(), fail);
        let created = test.create().await;
        let transfer = test.finish(created.id).await;
        assert_eq!(transfer.state, state, "{name}");
        assert_eq!(transfer.failure_reason, reason, "{name}");
        assert_eq!(
            test.wallet.hold_state(transfer.id).as_deref(),
            hold,
            "{name}"
        );
        // Keep schemas isolated per case by using the same tables sequentially.
    }
    let types: Vec<String> = sqlx::query_scalar("SELECT payload->>'type' FROM outbox ORDER BY seq")
        .fetch_all(&database.pool)
        .await
        .unwrap();
    assert!(types.contains(&"transfer.completed.v1".to_owned()));
    assert!(types.contains(&"transfer.failed.v1".to_owned()));

    database.cleanup().await;
}

#[tokio::test]
async fn saga_resumes_after_a_crash_and_rejects_stale_writes() {
    let Some(database) = TestSchema::new("resume").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let test = SagaTest::new(database.pool.clone(), HashMap::new());
    let created = test.create().await;

    let claimed = test.store.claim(1, Duration::from_millis(1)).await.unwrap();
    assert_eq!(claimed.len(), 1);
    test.wallet.hold(&claimed[0]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;

    let finished = test.finish(created.id).await;
    assert_eq!(finished.state, State::Completed);
    assert_eq!(test.wallet.calls("hold"), 2);
    assert_eq!(
        test.wallet.hold_state(created.id).as_deref(),
        Some("captured")
    );

    let error = test
        .store
        .advance(
            &claimed[0],
            State::FundsHeld,
            &Step::new("hold", "succeeded", ""),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), stale().code());

    database.cleanup().await;
}

#[tokio::test]
async fn risk_deny_fails_without_moving_money() {
    let Some(database) = TestSchema::new("deny").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let test = SagaTest::new(database.pool.clone(), HashMap::new());
    *test.risk.lock().unwrap() = Decision::Deny;
    let created = test.create().await;
    let transfer = test.finish(created.id).await;
    assert_eq!(transfer.state, State::Failed);
    assert_eq!(transfer.failure_reason, "risk_declined");
    assert_eq!(test.wallet.calls("hold"), 0);
    let decisions: Vec<String> =
        sqlx::query_scalar("SELECT decision FROM risk_decisions WHERE transfer_id = $1")
            .bind(created.id)
            .fetch_all(&database.pool)
            .await
            .unwrap();
    assert_eq!(decisions, ["deny"]);
    database.cleanup().await;
}

#[tokio::test]
async fn review_approves_rejects_or_times_out_and_is_audited() {
    let Some(database) = TestSchema::new("review").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };

    // Approved.
    let test = SagaTest::new(database.pool.clone(), HashMap::new());
    *test.risk.lock().unwrap() = Decision::Review;
    let mut store = test.store.clone();
    store.review_timeout = Duration::from_millis(200);
    let orchestrator = Arc::new({
        let mut value = Orchestrator::new(
            store.clone(),
            test.wallet.clone(),
            Arc::new(FixedRisk(test.risk.clone())),
        );
        value.backoff = Duration::from_millis(1);
        value
    });
    let created = test.create().await;
    orchestrator.run_once().await.unwrap();
    let transfer = store.get(created.id).await.unwrap();
    assert_eq!(transfer.state, State::InReview);
    assert_eq!(test.wallet.hold_state(created.id).as_deref(), Some("held"));
    let reviewer = Uuid::new_v4().to_string();
    let approved = store
        .review(
            &transfer,
            Verdict {
                approve: true,
                reviewer: reviewer.clone(),
                note: "called Alice".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(approved.state, State::FundsHeld);
    let second = store
        .review(
            &transfer,
            Verdict {
                approve: true,
                reviewer: reviewer.clone(),
                note: "again".to_owned(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(second.status(), 409);
    let actor: String = sqlx::query_scalar("SELECT actor FROM audit_log WHERE target = $1")
        .bind(created.id.to_string())
        .fetch_one(&database.pool)
        .await
        .unwrap();
    assert_eq!(actor, reviewer);
    let action: String = sqlx::query_scalar("SELECT action FROM audit_log WHERE target = $1")
        .bind(created.id.to_string())
        .fetch_one(&database.pool)
        .await
        .unwrap();
    assert_eq!(action, "transfer.approve");
    let captured = test.finish(created.id).await;
    assert_eq!(captured.state, State::Completed);

    // Rejected by a person.
    let test = SagaTest::new(database.pool.clone(), HashMap::new());
    *test.risk.lock().unwrap() = Decision::Review;
    let mut store = test.store.clone();
    store.review_timeout = Duration::from_millis(200);
    let created = test.create().await;
    test.orchestrator.run_once().await.unwrap();
    let transfer = store.get(created.id).await.unwrap();
    store
        .review(
            &transfer,
            Verdict {
                approve: false,
                reviewer: Uuid::new_v4().to_string(),
                note: "Alice didn't send it".to_owned(),
            },
        )
        .await
        .unwrap();
    let finished = test.finish(created.id).await;
    assert_eq!(finished.state, State::Reversed);
    assert_eq!(finished.failure_reason, "review_rejected");
    assert_eq!(
        test.wallet.hold_state(created.id).as_deref(),
        Some("released")
    );

    // Nobody decides: the review times out.
    let test = SagaTest::new(database.pool.clone(), HashMap::new());
    *test.risk.lock().unwrap() = Decision::Review;
    let mut store = test.store.clone();
    store.review_timeout = Duration::from_millis(200);
    let orchestrator = Arc::new({
        let mut value = Orchestrator::new(
            store.clone(),
            test.wallet.clone(),
            Arc::new(FixedRisk(test.risk.clone())),
        );
        value.backoff = Duration::from_millis(1);
        value
    });
    let created = test.create().await;
    orchestrator.run_once().await.unwrap();
    let mut finished = store.get(created.id).await.unwrap();
    for _ in 0..100 {
        orchestrator.run_once().await.unwrap();
        finished = store.get(created.id).await.unwrap();
        if finished.state.is_final() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(finished.state, State::Reversed);
    assert_eq!(finished.failure_reason, "review_timed_out");
    assert_eq!(
        test.wallet.hold_state(created.id).as_deref(),
        Some("released")
    );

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

fn token(user: Uuid, roles: &[&str]) -> String {
    signer()
        .issue(
            user,
            Utc::now(),
            &roles
                .iter()
                .map(|role| (*role).to_owned())
                .collect::<Vec<_>>(),
        )
        .unwrap()
}

fn wake_flag() -> (Arc<dyn Fn() + Send + Sync>, Arc<AtomicBool>) {
    let woke = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&woke);
    (Arc::new(move || flag.store(true, Ordering::SeqCst)), woke)
}

async fn start(service: transfer::domain::Service) -> (MicroService, TransferServiceClient) {
    let rpc = MicroService::builder()
        .name("transfer")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    transfer::handler::transfer_service::register(rpc.server(), service, verifier()).unwrap();
    rpc.start().await.unwrap();
    let client = TransferServiceClient::new(rpc.client().clone(), "transfer");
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

fn create_request(
    from: Uuid,
    to: Uuid,
    amount: i64,
    currency: &str,
    key: &str,
) -> pb::CreateTransferRequest {
    pb::CreateTransferRequest {
        idempotency_key: key.to_owned(),
        from_wallet_id: from.to_string(),
        to_wallet_id: to.to_string(),
        amount,
        currency: currency.to_owned(),
    }
}

#[tokio::test]
async fn grpc_create_validates_fields_and_requires_auth_and_key() {
    let Some(database) = TestSchema::new("grpc-validate").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (wake, woke) = wake_flag();
    let service = transfer::domain::Service::new(Store::new(database.pool.clone()), wake);
    let (rpc, transfers) = start(service).await;
    let user = Uuid::new_v4();
    let token = token(user, &[]);
    let from = Uuid::new_v4();
    let to = Uuid::new_v4();

    let anonymous_error = check(
        transfers
            .create_transfer(&anonymous(), &create_request(from, to, 1500, "USD", "key"))
            .await,
    )
    .unwrap_err();
    assert_eq!(anonymous_error.status(), 401);
    assert_eq!(anonymous_error.code(), ErrorCode::Unauthenticated.code());

    let no_key = check(
        transfers
            .create_transfer(
                &authorized(&token),
                &create_request(from, to, 1500, "USD", ""),
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(no_key.status(), 400);
    assert_eq!(no_key.code(), ErrorCode::IdempotencyKeyRequired.code());
    assert!(
        no_key.message().contains("Idempotency-Key"),
        "{}",
        no_key.message()
    );

    let base = || create_request(from, to, 1500, "USD", &Uuid::new_v4().to_string());
    let cases: Vec<(&str, pb::CreateTransferRequest, &str)> = vec![
        ("valid", base(), ""),
        (
            "from is not an ID",
            pb::CreateTransferRequest {
                from_wallet_id: "alice".to_owned(),
                ..base()
            },
            "from",
        ),
        (
            "to is not an ID",
            pb::CreateTransferRequest {
                to_wallet_id: "bob".to_owned(),
                ..base()
            },
            "to",
        ),
        (
            "to is from",
            create_request(from, from, 1500, "USD", &Uuid::new_v4().to_string()),
            "to",
        ),
        (
            "zero amount",
            create_request(from, to, 0, "USD", &Uuid::new_v4().to_string()),
            "amount",
        ),
        (
            "negative amount",
            create_request(from, to, -1500, "USD", &Uuid::new_v4().to_string()),
            "amount",
        ),
        (
            "over a million dollars",
            create_request(from, to, 100_000_001, "USD", &Uuid::new_v4().to_string()),
            "amount",
        ),
        (
            "lowercase currency",
            create_request(from, to, 1500, "usd", &Uuid::new_v4().to_string()),
            "currency",
        ),
        (
            "no currency",
            create_request(from, to, 1500, "", &Uuid::new_v4().to_string()),
            "currency",
        ),
    ];
    for (name, request, field) in cases {
        match check(
            transfers
                .create_transfer(&authorized(&token), &request)
                .await,
        ) {
            Ok(response) => {
                assert_eq!(field, "", "{name}: unexpected success");
                assert_eq!(response.transfer.unwrap().state, "pending");
            }
            Err(error) => {
                assert!(!field.is_empty(), "{name}: expected success: {error:?}");
                assert_eq!(error.status(), 422, "{name}: {error:?}");
                assert_eq!(
                    error.code(),
                    ErrorCode::InvalidInput.code(),
                    "{name}: {error:?}"
                );
                assert!(
                    error
                        .fields()
                        .is_some_and(|fields| fields.contains_key(field)),
                    "{name}: {} misses {field}",
                    error.message()
                );
            }
        }
    }
    assert!(woke.load(Ordering::SeqCst));

    rpc.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_create_is_idempotent_and_owner_scoped() {
    let Some(database) = TestSchema::new("grpc-idem").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (wake, _) = wake_flag();
    let service = transfer::domain::Service::new(Store::new(database.pool.clone()), wake);
    let (rpc, transfers) = start(service).await;
    let user = Uuid::new_v4();
    let other = Uuid::new_v4();
    let user_token = token(user, &[]);
    let from = Uuid::new_v4();
    let to = Uuid::new_v4();

    let request = create_request(from, to, 1500, "USD", "transfer-1");
    let first_ctx = authorized(&user_token);
    let first = transfers
        .create_transfer(&first_ctx, &request)
        .await
        .unwrap();
    assert!(first_ctx.response_value(REPLAYED_HEADER).is_none());
    let created = first.transfer.unwrap();
    assert_eq!(created.state, "pending");
    assert_eq!(created.from_wallet_id, from.to_string());
    assert_eq!(created.to_wallet_id, to.to_string());

    let replay_ctx = authorized(&user_token);
    let replay = transfers
        .create_transfer(&replay_ctx, &request)
        .await
        .unwrap();
    assert_eq!(replay.transfer.unwrap().id, created.id);
    assert_eq!(
        replay_ctx.response_value(REPLAYED_HEADER).as_deref(),
        Some("true")
    );

    let reused = check(
        transfers
            .create_transfer(
                &authorized(&user_token),
                &create_request(from, to, 2500, "USD", "transfer-1"),
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(reused.status(), 422);
    assert_eq!(reused.code(), ErrorCode::IdempotencyKeyReused.code());
    assert!(
        reused.message().contains("Idempotency-Key"),
        "{}",
        reused.message()
    );

    let owner_get = transfers
        .get_transfer(
            &authorized(&user_token),
            &pb::GetTransferRequest {
                transfer_id: created.id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(owner_get.transfer.unwrap().id, created.id);

    let other_get = check(
        transfers
            .get_transfer(
                &authorized(&token(other, &[])),
                &pb::GetTransferRequest {
                    transfer_id: created.id.clone(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(other_get.status(), 404);
    assert_eq!(other_get.code(), ErrorCode::NotFound.code());
    assert_eq!(other_get.message(), "transfer not found");

    let invalid_get = check(
        transfers
            .get_transfer(
                &authorized(&user_token),
                &pb::GetTransferRequest {
                    transfer_id: "nope".to_owned(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(invalid_get.status(), 404);
    assert_eq!(invalid_get.code(), ErrorCode::NotFound.code());
    assert_eq!(invalid_get.message(), "transfer not found");

    rpc.stop().await.unwrap();
    database.cleanup().await;
}

struct FakeWalletInfo {
    wallets: HashMap<Uuid, WalletDetails>,
}

#[rust_micro::async_trait]
impl WalletInfo for FakeWalletInfo {
    async fn describe_wallet(&self, id: Uuid) -> Result<WalletDetails, AppError> {
        self.wallets
            .get(&id)
            .cloned()
            .ok_or_else(|| rejection("wallet_not_found"))
    }
}

#[tokio::test]
async fn grpc_create_preflights_wallets() {
    let Some(database) = TestSchema::new("grpc-preflight").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let user = Uuid::new_v4();
    let from = Uuid::new_v4();
    let to = Uuid::new_v4();
    let usd = |owner: Uuid, frozen: bool| WalletDetails {
        owner_id: owner,
        currency: "USD".to_owned(),
        frozen,
        created_at: Utc::now(),
    };
    let cases: Vec<(&str, HashMap<Uuid, WalletDetails>, &str)> = vec![
        (
            "from missing",
            HashMap::from([(to, usd(Uuid::new_v4(), false))]),
            "from",
        ),
        (
            "from frozen",
            HashMap::from([(from, usd(user, true)), (to, usd(Uuid::new_v4(), false))]),
            "from",
        ),
        (
            "from currency",
            HashMap::from([
                (
                    from,
                    WalletDetails {
                        currency: "EUR".to_owned(),
                        ..usd(user, false)
                    },
                ),
                (to, usd(Uuid::new_v4(), false)),
            ]),
            "currency",
        ),
        (
            "from not owned",
            HashMap::from([
                (from, usd(Uuid::new_v4(), false)),
                (to, usd(Uuid::new_v4(), false)),
            ]),
            "from",
        ),
        (
            "to missing",
            HashMap::from([(from, usd(user, false))]),
            "to",
        ),
        (
            "to currency",
            HashMap::from([
                (from, usd(user, false)),
                (
                    to,
                    WalletDetails {
                        currency: "EUR".to_owned(),
                        ..usd(Uuid::new_v4(), false)
                    },
                ),
            ]),
            "to",
        ),
        (
            "to frozen",
            HashMap::from([(from, usd(user, false)), (to, usd(Uuid::new_v4(), true))]),
            "to",
        ),
    ];
    for (name, wallets, field) in cases {
        let (wake, _) = wake_flag();
        let service = transfer::domain::Service::new(Store::new(database.pool.clone()), wake)
            .with_wallet(Arc::new(FakeWalletInfo { wallets }));
        let (rpc, transfers) = start(service).await;
        let request = create_request(from, to, 100, "USD", &Uuid::new_v4().to_string());
        let error = check(
            transfers
                .create_transfer(&authorized(&token(user, &[])), &request)
                .await,
        )
        .unwrap_err();
        assert_eq!(error.status(), 422, "{name}: {error:?}");
        assert_eq!(
            error.code(),
            ErrorCode::InvalidInput.code(),
            "{name}: {error:?}"
        );
        assert!(
            error
                .fields()
                .is_some_and(|fields| fields.contains_key(field)),
            "{name}: {} misses {field}",
            error.message()
        );
        rpc.stop().await.unwrap();
    }
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_review_requires_the_reviewer_role_and_records_the_verdict() {
    let Some(database) = TestSchema::new("grpc-review").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let (wake, woke) = wake_flag();
    let service = transfer::domain::Service::new(Store::new(database.pool.clone()), wake);
    let (rpc, transfers) = start(service).await;
    let store = Store::new(database.pool.clone());
    let user = Uuid::new_v4();
    let (created, _) = store
        .create(CreateTransferParams {
            user_id: user,
            idempotency_key: "k".to_owned(),
            from_wallet_id: Uuid::new_v4(),
            to_wallet_id: Uuid::new_v4(),
            amount: 1500,
            currency: "USD".to_owned(),
            trace_context: json!({}),
        })
        .await
        .unwrap();
    let in_review = store
        .advance(
            &created,
            State::InReview,
            &Step::new("hold", "succeeded", ""),
        )
        .await
        .unwrap();
    assert_eq!(in_review.state, State::InReview);

    let reviewer = Uuid::new_v4();
    let reviewer_token = token(reviewer, &["reviewer"]);
    let request = pb::ApproveTransferRequest {
        transfer_id: created.id.to_string(),
        note: "called Alice".to_owned(),
    };

    let forbidden = check(
        transfers
            .approve_transfer(&authorized(&token(Uuid::new_v4(), &[])), &request)
            .await,
    )
    .unwrap_err();
    assert_eq!(forbidden.status(), 403);
    assert_eq!(forbidden.code(), ErrorCode::Forbidden.code());
    assert!(
        forbidden.message().contains("only a reviewer may do this"),
        "{}",
        forbidden.message()
    );

    let empty_note = pb::ApproveTransferRequest {
        note: String::new(),
        ..request.clone()
    };
    let empty_error = check(
        transfers
            .approve_transfer(&authorized(&reviewer_token), &empty_note)
            .await,
    )
    .unwrap_err();
    assert_eq!(empty_error.status(), 422);
    assert_eq!(empty_error.code(), ErrorCode::InvalidInput.code());
    assert!(
        empty_error
            .fields()
            .is_some_and(|fields| fields.contains_key("note")),
        "{}",
        empty_error.message()
    );

    let approved = transfers
        .approve_transfer(&authorized(&reviewer_token), &request)
        .await
        .unwrap();
    let body = approved.transfer.unwrap();
    assert_eq!(body.state, "funds_held");
    assert!(woke.load(Ordering::SeqCst));

    let audit: (String, String) =
        sqlx::query_as("SELECT actor, action FROM audit_log WHERE target = $1")
            .bind(created.id.to_string())
            .fetch_one(&database.pool)
            .await
            .unwrap();
    assert_eq!(audit, (reviewer.to_string(), "transfer.approve".to_owned()));

    let detail_request = pb::GetReviewTransferDetailRequest {
        transfer_id: created.id.to_string(),
    };
    let detail_denied = check(
        transfers
            .get_review_transfer_detail(&authorized(&token(Uuid::new_v4(), &[])), &detail_request)
            .await,
    )
    .unwrap_err();
    assert_eq!(detail_denied.status(), 403);
    assert_eq!(detail_denied.code(), ErrorCode::Forbidden.code());
    let detail = transfers
        .get_review_transfer_detail(&authorized(&reviewer_token), &detail_request)
        .await
        .unwrap()
        .detail
        .unwrap();
    assert_eq!(detail.user_id, user.to_string());
    assert_eq!(detail.transfer.unwrap().state, "funds_held");
    assert!(
        detail
            .risk_decisions
            .iter()
            .any(|decision| decision.decision == "approve" && decision.note == "called Alice")
    );
    assert!(detail.steps.iter().any(|step| step.step == "hold"));
    assert!(
        detail
            .risk_decisions
            .iter()
            .any(|decision| decision.decision == "approve")
    );

    let audit_request = pb::ListAuditLogRequest {
        query: "APPROVE".to_owned(),
        ..Default::default()
    };
    let audit_denied = check(
        transfers
            .list_audit_log(&authorized(&reviewer_token), &audit_request)
            .await,
    )
    .unwrap_err();
    assert_eq!(audit_denied.status(), 403);
    assert_eq!(audit_denied.code(), ErrorCode::Forbidden.code());
    let audit_page = transfers
        .list_audit_log(
            &authorized(&token(Uuid::new_v4(), &["admin"])),
            &audit_request,
        )
        .await
        .unwrap();
    assert_eq!(audit_page.entries.len(), 1);
    assert_eq!(audit_page.entries[0].actor, reviewer.to_string());
    assert_eq!(audit_page.entries[0].action, "transfer.approve");
    assert_eq!(audit_page.entries[0].target, created.id.to_string());
    let audit_details: serde_json::Value =
        serde_json::from_str(&audit_page.entries[0].details).unwrap();
    assert_eq!(audit_details["note"], "called Alice");
    let admin_ctx = authorized(&token(Uuid::new_v4(), &["admin"]));
    let by_action = transfers
        .list_audit_log(
            &admin_ctx,
            &pb::ListAuditLogRequest {
                action: "transfer.approve".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(by_action.entries.len(), 1);
    let other_action = transfers
        .list_audit_log(
            &admin_ctx,
            &pb::ListAuditLogRequest {
                action: "transfer.reject".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(other_action.entries.is_empty());
    let now = Utc::now().timestamp();
    let in_range = transfers
        .list_audit_log(
            &admin_ctx,
            &pb::ListAuditLogRequest {
                from: Some(prost_types::Timestamp {
                    seconds: now - 60,
                    nanos: 0,
                }),
                to: Some(prost_types::Timestamp {
                    seconds: now + 60,
                    nanos: 0,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(in_range.entries.len(), 1);
    let bad_range = check(
        transfers
            .list_audit_log(
                &admin_ctx,
                &pb::ListAuditLogRequest {
                    from: Some(prost_types::Timestamp {
                        seconds: now + 60,
                        nanos: 0,
                    }),
                    to: Some(prost_types::Timestamp {
                        seconds: now - 60,
                        nanos: 0,
                    }),
                    ..Default::default()
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(bad_range.status(), 422);
    assert_eq!(bad_range.code(), ErrorCode::InvalidInput.code());
    assert!(
        bad_range
            .fields()
            .is_some_and(|fields| fields.contains_key("to")),
        "{}",
        bad_range.message()
    );

    rpc.stop().await.unwrap();
    database.cleanup().await;
}

#[test]
fn wallet_errors_map_to_rejection_reasons() {
    let cases = [
        (
            AppError::not_found_message("wallet not found"),
            "wallet_not_found",
        ),
        (
            AppError::from(ErrorCode::InsufficientFunds),
            "insufficient_funds",
        ),
        (AppError::from(ErrorCode::WalletFrozen), "wallet_frozen"),
        (
            AppError::validation(BTreeMap::from([(
                "wallet_id".to_owned(),
                "must be a UUID".to_owned(),
            )])),
            "invalid_request",
        ),
        (
            AppError::conflict().detail("hold 1 has different terms"),
            "failed_precondition",
        ),
    ];
    for (error, reason) in cases {
        let mapped = transfer::domain::wallet::classify_wallet_error(error);
        assert_eq!(rejection_reason(&mapped), Some(reason));
    }
}

#[tokio::test]
async fn transfer_queries_cover_saga_progression_and_outbox() {
    let Some(db) = TestSchema::new("transfer").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let user_id = Uuid::new_v4();
    let from_wallet_id = Uuid::new_v4();
    let to_wallet_id = Uuid::new_v4();
    let trace = json!({"traceparent": "00-abc-01"});
    let created = transfer::dao::create_transfer(
        &db.pool,
        CreateTransferParams {
            user_id,
            idempotency_key: "transfer-1".to_owned(),
            from_wallet_id,
            to_wallet_id,
            amount: 500,
            currency: "USD".to_owned(),
            trace_context: trace.clone(),
        },
    )
    .await
    .expect("create transfer")
    .expect("a new transfer");
    assert_eq!(created.state, "pending");
    assert_eq!(created.version, 1);
    assert_eq!(created.attempts, 0);
    assert_eq!(created.trace_context, trace);
    assert!(
        transfer::dao::create_transfer(
            &db.pool,
            CreateTransferParams {
                user_id,
                idempotency_key: "transfer-1".to_owned(),
                from_wallet_id,
                to_wallet_id,
                amount: 500,
                currency: "USD".to_owned(),
                trace_context: trace,
            },
        )
        .await
        .expect("duplicate transfer")
        .is_none()
    );
    assert_eq!(
        transfer::dao::get_transfer(&db.pool, created.id)
            .await
            .expect("get transfer")
            .expect("transfer exists")
            .id,
        created.id
    );
    assert_eq!(
        transfer::dao::get_transfer_by_key(
            &db.pool,
            GetTransferByKeyParams {
                user_id,
                idempotency_key: "transfer-1".to_owned(),
            },
        )
        .await
        .expect("get transfer by key")
        .expect("transfer exists")
        .id,
        created.id
    );

    let claimed = transfer::dao::claim_transfers(
        &db.pool,
        ClaimTransfersParams {
            lease_until: Utc::now() + chrono::Duration::seconds(30),
            batch_size: 10,
        },
    )
    .await
    .expect("claim transfers");
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, created.id);
    assert_eq!(claimed[0].version, 2);

    let advanced = transfer::dao::advance_transfer(
        &db.pool,
        AdvanceTransferParams {
            next_state: "funds_held".to_owned(),
            failure_reason: String::new(),
            wait_seconds: 0.0,
            id: created.id,
            state: "pending".to_owned(),
            version: claimed[0].version,
        },
    )
    .await
    .expect("advance transfer")
    .expect("the version matched");
    assert_eq!(advanced.state, "funds_held");
    assert_eq!(advanced.version, 3);

    assert_eq!(
        transfer::dao::retry_transfer(
            &db.pool,
            RetryTransferParams {
                retry_at: Utc::now(),
                id: created.id,
                version: advanced.version,
            },
        )
        .await
        .expect("retry transfer"),
        1
    );
    let retried = transfer::dao::get_transfer(&db.pool, created.id)
        .await
        .expect("get retried transfer")
        .expect("transfer exists");
    assert_eq!(retried.attempts, 1);
    assert_eq!(retried.version, 4);

    let completed = transfer::dao::advance_transfer(
        &db.pool,
        AdvanceTransferParams {
            next_state: "completed".to_owned(),
            failure_reason: String::new(),
            wait_seconds: 0.0,
            id: created.id,
            state: "funds_held".to_owned(),
            version: retried.version,
        },
    )
    .await
    .expect("complete transfer")
    .expect("the version matched");
    assert_eq!(completed.state, "completed");
    assert!(
        transfer::dao::advance_transfer(
            &db.pool,
            AdvanceTransferParams {
                next_state: "failed".to_owned(),
                failure_reason: "stale".to_owned(),
                wait_seconds: 0.0,
                id: created.id,
                state: "funds_held".to_owned(),
                version: retried.version,
            },
        )
        .await
        .expect("stale advance")
        .is_none()
    );
    assert!(
        transfer::dao::paid_before(
            &db.pool,
            PaidBeforeParams {
                user_id,
                to_wallet_id,
            },
        )
        .await
        .expect("paid before")
    );

    transfer::dao::insert_step(
        &db.pool,
        InsertStepParams {
            transfer_id: created.id,
            step: "hold".to_owned(),
            outcome: "succeeded".to_owned(),
            detail: String::new(),
        },
    )
    .await
    .expect("insert step");
    transfer::dao::insert_decision(
        &db.pool,
        InsertDecisionParams {
            transfer_id: created.id,
            decision: "allow".to_owned(),
            reasons: vec!["trusted".to_owned()],
            decided_by: "risk".to_owned(),
            note: String::new(),
        },
    )
    .await
    .expect("insert risk decision");
    let steps: i64 =
        sqlx::query_scalar("SELECT count(*) FROM transfer_steps WHERE transfer_id = $1")
            .bind(created.id)
            .fetch_one(&db.pool)
            .await
            .expect("count steps");
    let decisions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM risk_decisions WHERE transfer_id = $1")
            .bind(created.id)
            .fetch_one(&db.pool)
            .await
            .expect("count decisions");
    assert_eq!((steps, decisions), (1, 1));

    let event_id = Uuid::new_v4();
    let payload = r#"{"b":1,"a":2}"#.to_owned();
    transfer::dao::insert_outbox_event(
        &db.pool,
        InsertOutboxEventParams {
            event_id,
            subject: "transfer.events.completed".to_owned(),
            payload: payload.clone(),
            trace_context: json!({"traceparent": "00-outbox-01"}),
        },
    )
    .await
    .expect("insert outbox event");
    let stored: (String, serde_json::Value) =
        sqlx::query_as("SELECT payload::text, trace_context FROM outbox WHERE event_id = $1")
            .bind(event_id)
            .fetch_one(&db.pool)
            .await
            .expect("read outbox event");
    assert_eq!(stored.0, payload);
    assert_eq!(stored.1, json!({"traceparent": "00-outbox-01"}));
    db.cleanup().await;
}

#[test]
fn review_cursor_roundtrips_and_rejects_garbage() {
    use transfer::domain::pagination;

    let at = Utc::now();
    let id = Uuid::new_v4();
    assert_eq!(
        pagination::decode(&pagination::encode(at, id)).unwrap(),
        (at, id)
    );
    let error = pagination::decode("not-a-cursor").unwrap_err();
    assert_eq!(error.status(), 422);
    assert!(error.fields().unwrap().contains_key("cursor"));
}

#[test]
fn audit_cursor_roundtrips_and_rejects_garbage() {
    use transfer::domain::audit;

    let at = Utc::now();
    assert_eq!(audit::decode(&audit::encode(at, 42)).unwrap(), (at, 42));
    let error = audit::decode("not-a-cursor").unwrap_err();
    assert_eq!(error.status(), 422);
    assert!(error.fields().unwrap().contains_key("cursor"));
}

#[tokio::test]
async fn review_queue_lists_in_review_oldest_first_with_reasons() {
    let Some(database) = TestSchema::new("review-queue").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let store = Store::new(database.pool.clone());
    let user = Uuid::new_v4();
    let mut created = Vec::new();
    for key in ["older", "newer", "pending"] {
        let (transfer, _) = store
            .create(CreateTransferParams {
                user_id: user,
                idempotency_key: key.to_owned(),
                from_wallet_id: Uuid::new_v4(),
                to_wallet_id: Uuid::new_v4(),
                amount: 1500,
                currency: "USD".to_owned(),
                trace_context: json!({}),
            })
            .await
            .unwrap();
        created.push(transfer);
    }
    let pending = created.pop().unwrap();
    let newer = store
        .advance(
            &created[1],
            State::InReview,
            &Step::new("hold", "succeeded", ""),
        )
        .await
        .unwrap();
    let older = store
        .advance(
            &created[0],
            State::InReview,
            &Step::new("hold", "succeeded", ""),
        )
        .await
        .unwrap();
    sqlx::query("UPDATE transfers SET updated_at = now() - interval '2 hours' WHERE id = $1")
        .bind(older.id)
        .execute(&database.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE transfers SET updated_at = now() - interval '1 hour' WHERE id = $1")
        .bind(newer.id)
        .execute(&database.pool)
        .await
        .unwrap();
    for (reasons, note) in [
        (vec!["first".to_owned()], "first"),
        (
            vec!["high amount".to_owned(), "new wallet".to_owned()],
            "second",
        ),
    ] {
        transfer::dao::insert_decision(
            &database.pool,
            InsertDecisionParams {
                transfer_id: older.id,
                decision: "review".to_owned(),
                reasons,
                decided_by: "risk".to_owned(),
                note: note.to_owned(),
            },
        )
        .await
        .unwrap();
    }

    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
    let service = transfer::domain::Service::new(store, wake);

    let page = service.list_review(None, 0).await.unwrap();
    assert_eq!(page.transfers.len(), 2);
    assert_eq!(page.transfers[0].transfer.id, older.id);
    assert_eq!(
        page.transfers[0].risk_reasons,
        ["high amount", "new wallet"]
    );
    assert_eq!(page.transfers[1].transfer.id, newer.id);
    assert!(page.transfers[1].risk_reasons.is_empty());
    assert_ne!(page.transfers[0].transfer.id, pending.id);
    assert!(page.next_cursor.is_none());

    let first = service.list_review(None, 1).await.unwrap();
    assert_eq!(first.transfers.len(), 1);
    assert_eq!(first.transfers[0].transfer.id, older.id);
    assert!(first.next_cursor.is_some());
    let second = service
        .list_review(first.next_cursor.as_deref(), 1)
        .await
        .unwrap();
    assert_eq!(second.transfers.len(), 1);
    assert_eq!(second.transfers[0].transfer.id, newer.id);
    assert!(second.next_cursor.is_none());

    let bad_cursor = service.list_review(Some("nope"), 20).await.unwrap_err();
    assert_eq!(bad_cursor.status(), 422);
    assert!(bad_cursor.fields().unwrap().contains_key("cursor"));
    let bad_limit = service.list_review(None, 101).await.unwrap_err();
    assert_eq!(bad_limit.status(), 422);
    assert!(bad_limit.fields().unwrap().contains_key("limit"));

    database.cleanup().await;
}

#[test]
fn transfer_mtls_rules_allow_admin_review_and_keep_gateway_public() {
    let rules = transfer::server::authorizer_rules();
    let peers = |endpoint: &str| {
        rules
            .iter()
            .find(|(name, _)| *name == endpoint)
            .map(|(_, peers)| *peers)
            .unwrap_or_else(|| panic!("no rule for {endpoint}"))
    };
    assert_eq!(peers("TransferService.ListReviewTransfers"), ["admin"]);
    assert_eq!(peers("TransferService.ListTransfers"), ["admin"]);
    assert_eq!(peers("TransferService.GetReviewTransferDetail"), ["admin"]);
    assert_eq!(peers("TransferService.ListAuditLog"), ["admin"]);
    assert_eq!(peers("TransferService.ApproveTransfer"), ["admin", "ops"]);
    assert_eq!(peers("TransferService.RejectTransfer"), ["admin", "ops"]);
    assert_eq!(peers("TransferService"), ["gateway"]);
}

#[tokio::test]
async fn grpc_list_review_requires_reviewer_and_maps_queue() {
    let Some(database) = TestSchema::new("grpc-review-queue").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let store = Store::new(database.pool.clone());
    let user = Uuid::new_v4();
    let (created, _) = store
        .create(CreateTransferParams {
            user_id: user,
            idempotency_key: "queue".to_owned(),
            from_wallet_id: Uuid::new_v4(),
            to_wallet_id: Uuid::new_v4(),
            amount: 1500,
            currency: "USD".to_owned(),
            trace_context: json!({}),
        })
        .await
        .unwrap();
    let reviewed = store
        .advance(
            &created,
            State::InReview,
            &Step::new("hold", "succeeded", ""),
        )
        .await
        .unwrap();
    transfer::dao::insert_decision(
        &database.pool,
        InsertDecisionParams {
            transfer_id: created.id,
            decision: "review".to_owned(),
            reasons: vec!["high amount".to_owned()],
            decided_by: "risk".to_owned(),
            note: String::new(),
        },
    )
    .await
    .unwrap();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
    let service = transfer::domain::Service::new(store, wake);
    let (rpc, client) = start(service).await;
    let request = pb::ListReviewTransfersRequest {
        cursor: String::new(),
        limit: 0,
    };

    let denied = check(
        client
            .list_review_transfers(&authorized(&token(Uuid::new_v4(), &[])), &request)
            .await,
    )
    .unwrap_err();
    assert_eq!(denied.status(), 403);
    assert_eq!(denied.code(), ErrorCode::Forbidden.code());

    let page = client
        .list_review_transfers(&authorized(&token(Uuid::new_v4(), &["reviewer"])), &request)
        .await
        .unwrap();
    assert_eq!(page.transfers.len(), 1);
    let item = &page.transfers[0];
    assert_eq!(item.user_id, user.to_string());
    assert_eq!(item.risk_reasons, ["high amount"]);
    assert!(item.review_requested_at.is_some());
    assert_eq!(item.transfer.as_ref().unwrap().id, reviewed.id.to_string());

    rpc.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_list_transfers_filters_history_and_pages() {
    let Some(database) = TestSchema::new("grpc-transfers").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let store = Store::new(database.pool.clone());
    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();
    let mut created = Vec::new();
    for (key, user) in [("older", user_a), ("middle", user_b), ("newer", user_a)] {
        let (transfer, _) = store
            .create(CreateTransferParams {
                user_id: user,
                idempotency_key: key.to_owned(),
                from_wallet_id: Uuid::new_v4(),
                to_wallet_id: Uuid::new_v4(),
                amount: 1500,
                currency: "USD".to_owned(),
                trace_context: json!({}),
            })
            .await
            .unwrap();
        created.push(transfer);
    }
    let cases = [
        ("completed", "", 7200.0_f64),
        ("failed", "risk_declined", 3600.0),
        ("in_review", "", 0.0),
    ];
    for (index, (state, reason, offset)) in cases.into_iter().enumerate() {
        sqlx::query(
            "UPDATE transfers
             SET state = $1, failure_reason = $2,
                 created_at = now() - make_interval(secs => $3)
             WHERE id = $4",
        )
        .bind(state)
        .bind(reason)
        .bind(offset)
        .bind(created[index].id)
        .execute(&database.pool)
        .await
        .unwrap();
    }
    transfer::dao::insert_decision(
        &database.pool,
        InsertDecisionParams {
            transfer_id: created[2].id,
            decision: "review".to_owned(),
            reasons: vec!["high amount".to_owned()],
            decided_by: "risk".to_owned(),
            note: String::new(),
        },
    )
    .await
    .unwrap();

    let (wake, _) = wake_flag();
    let service = transfer::domain::Service::new(Store::new(database.pool.clone()), wake);
    let (rpc, client) = start(service).await;
    let reviewer_token = token(Uuid::new_v4(), &["reviewer"]);
    let admin_token = token(Uuid::new_v4(), &["admin"]);
    let request = pb::ListTransfersRequest {
        cursor: String::new(),
        limit: 0,
        state: String::new(),
        user_id: String::new(),
    };

    let denied = check(
        client
            .list_transfers(&authorized(&admin_token), &request)
            .await,
    )
    .unwrap_err();
    assert_eq!(denied.status(), 403);
    assert_eq!(denied.code(), ErrorCode::Forbidden.code());

    let all = client
        .list_transfers(&authorized(&reviewer_token), &request)
        .await
        .unwrap();
    let ids: Vec<_> = all
        .transfers
        .iter()
        .map(|item| item.transfer.as_ref().unwrap().id.clone())
        .collect();
    assert_eq!(
        ids,
        [
            created[2].id.to_string(),
            created[1].id.to_string(),
            created[0].id.to_string(),
        ]
    );
    assert_eq!(all.transfers[0].risk_reasons, ["high amount"]);
    assert_eq!(all.transfers[0].user_id, user_a.to_string());
    assert!(all.transfers[1].risk_reasons.is_empty());

    let completed = client
        .list_transfers(
            &authorized(&reviewer_token),
            &pb::ListTransfersRequest {
                state: "completed".to_owned(),
                ..request.clone()
            },
        )
        .await
        .unwrap();
    assert_eq!(completed.transfers.len(), 1);
    assert_eq!(
        completed.transfers[0].transfer.as_ref().unwrap().id,
        created[0].id.to_string()
    );

    let by_user = client
        .list_transfers(
            &authorized(&reviewer_token),
            &pb::ListTransfersRequest {
                user_id: user_a.to_string(),
                ..request.clone()
            },
        )
        .await
        .unwrap();
    assert_eq!(by_user.transfers.len(), 2);
    assert_eq!(
        by_user.transfers[0].transfer.as_ref().unwrap().id,
        created[2].id.to_string()
    );
    assert_eq!(
        by_user.transfers[1].transfer.as_ref().unwrap().id,
        created[0].id.to_string()
    );

    let first = client
        .list_transfers(
            &authorized(&reviewer_token),
            &pb::ListTransfersRequest {
                limit: 1,
                ..request.clone()
            },
        )
        .await
        .unwrap();
    assert_eq!(first.transfers.len(), 1);
    assert_eq!(
        first.transfers[0].transfer.as_ref().unwrap().id,
        created[2].id.to_string()
    );
    assert!(!first.next_cursor.is_empty());
    let second = client
        .list_transfers(
            &authorized(&reviewer_token),
            &pb::ListTransfersRequest {
                cursor: first.next_cursor,
                limit: 1,
                ..request.clone()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        second.transfers[0].transfer.as_ref().unwrap().id,
        created[1].id.to_string()
    );

    let bad_state = check(
        client
            .list_transfers(
                &authorized(&reviewer_token),
                &pb::ListTransfersRequest {
                    state: "unknown".to_owned(),
                    ..request.clone()
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(bad_state.status(), 422);
    assert_eq!(bad_state.code(), ErrorCode::InvalidInput.code());
    assert!(
        bad_state
            .fields()
            .is_some_and(|fields| fields.contains_key("state")),
        "{}",
        bad_state.message()
    );
    let bad_user = check(
        client
            .list_transfers(
                &authorized(&reviewer_token),
                &pb::ListTransfersRequest {
                    user_id: "nope".to_owned(),
                    ..request
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(bad_user.status(), 422);
    assert_eq!(bad_user.code(), ErrorCode::InvalidInput.code());
    assert!(
        bad_user
            .fields()
            .is_some_and(|fields| fields.contains_key("user_id")),
        "{}",
        bad_user.message()
    );

    rpc.stop().await.unwrap();
    database.cleanup().await;
}
