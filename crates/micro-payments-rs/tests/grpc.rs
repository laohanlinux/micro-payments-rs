//! Wallet gRPC (rust-micro proto RPC) coverage.

mod common;
use common::Signer;

use std::{
    str::FromStr as _,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use chrono::Utc;
use micro_payments_rs::{
    db::migrations,
    money::provider::Static,
    platform::{authn::Verifier, idempotency::Store as KeyStore},
    wallet::{
        self, Service as WalletService, Store as WalletStore,
        grpc::{HoldServiceClient, WalletServiceClient, pb},
    },
};
use rust_micro::{
    Context, broker::memory::MemoryBroker, cmd::Config, registry::memory::MemoryRegistry,
    service::Service as MicroService, transport::memory::MemoryTransport,
};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

const ADMIN_SETUP_LOCK: i64 = 0x6d69_6372_6f5f_7464;
const RATES: &str = r#"{"USD/EUR":"0.9215","EUR/USD":"1.0852"}"#;

fn key_pem() -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend(std::iter::repeat_n(11_u8, 32));
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n").into_bytes()
}

fn wallet_service(pool: &PgPool) -> WalletService {
    WalletService::new(WalletStore::new(pool.clone())).with_fx(
        Arc::new(Static::from_json(RATES).unwrap()),
        Duration::from_secs(60),
        50,
    )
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
            "micro_payments_grpc_{prefix}_{}_{}",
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

struct Harness {
    service: MicroService,
    wallet: WalletServiceClient,
    holds: HoldServiceClient,
    token: String,
    user: Uuid,
}

async fn start(pool: &PgPool) -> Harness {
    let signer = Signer::from_pem(&key_pem(), Duration::from_secs(900)).unwrap();
    let verifier = Verifier::from_public_key(signer.public_key()).unwrap();
    let user = Uuid::new_v4();
    let token = signer.issue(user, Utc::now(), &[]).unwrap();

    let service = MicroService::builder()
        .name("wallet")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(Config {
            server_address: "127.0.0.1:0".to_owned(),
            ..Config::default()
        })
        .build()
        .unwrap();
    wallet::grpc::register(
        service.server(),
        wallet_service(pool),
        KeyStore::new(pool.clone()),
        verifier,
    )
    .unwrap();
    service.start().await.unwrap();

    let client = service.client().clone();
    let wallet = WalletServiceClient::new(client.clone(), "wallet");
    let holds = HoldServiceClient::new(client, "wallet");
    Harness {
        service,
        wallet,
        holds,
        token,
        user,
    }
}

fn authorized(token: &str) -> Context {
    let mut ctx = Context::new(rust_micro::util::unique_id(""));
    ctx.set_value("Authorization", format!("Bearer {token}"));
    ctx
}

fn anonymous() -> Context {
    Context::new(rust_micro::util::unique_id(""))
}

#[tokio::test]
async fn grpc_wallets_deposits_and_ids_round_trip() {
    let Some(database) = TestSchema::new("roundtrip").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;

    let created = harness
        .wallet
        .create_wallet(
            &authorized(&harness.token),
            &pb::CreateWalletRequest {
                currency: "USD".to_owned(),
            },
        )
        .await
        .unwrap()
        .wallet
        .unwrap();
    assert_eq!(created.currency, "USD");
    assert_eq!(created.owner_id, harness.user.to_string());
    assert!(!created.frozen);
    let wallet_id = created.id.clone();

    let deposit = pb::DepositRequest {
        idempotency_key: "deposit-1".to_owned(),
        wallet_id: wallet_id.clone(),
        amount: Some(pb::Money {
            amount_minor: 1050,
            currency: "USD".to_owned(),
        }),
    };
    let first = harness
        .wallet
        .deposit(&authorized(&harness.token), &deposit)
        .await
        .unwrap();
    assert_eq!(first.amount.as_ref().unwrap().amount_minor, 1050);
    let first_id = first.transaction_id.clone();

    let replay = harness
        .wallet
        .deposit(&authorized(&harness.token), &deposit)
        .await
        .unwrap();
    assert_eq!(replay.transaction_id, first_id);

    let balance = harness
        .wallet
        .get_balance(
            &authorized(&harness.token),
            &pb::GetBalanceRequest {
                wallet_id: wallet_id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(balance.wallet_id, wallet_id);
    assert_eq!(balance.balance.unwrap().amount_minor, 1050);

    let unknown = harness
        .wallet
        .get_wallet(
            &authorized(&harness.token),
            &pb::GetWalletRequest {
                wallet_id: "not-a-uuid".to_owned(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(unknown.code, 422);
    assert_eq!(unknown.detail, "invalid input: wallet_id");

    let missing = harness
        .wallet
        .get_wallet(
            &anonymous(),
            &pb::GetWalletRequest {
                wallet_id: wallet_id.clone(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(missing.code, 401);
    assert_eq!(missing.detail, "unauthenticated: missing bearer token");

    let absent = harness
        .wallet
        .get_wallet(
            &authorized(&harness.token),
            &pb::GetWalletRequest {
                wallet_id: Uuid::new_v4().to_string(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(absent.code, 404);
    assert_eq!(absent.detail, "wallet not found");

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_transfers_are_idempotent_and_report_insufficient_funds() {
    let Some(database) = TestSchema::new("transfer").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;
    let from = wallet_service(&database.pool)
        .create_wallet(&harness.user.to_string(), "USD")
        .await
        .unwrap()
        .id;
    let to = wallet_service(&database.pool)
        .create_wallet(&Uuid::new_v4().to_string(), "USD")
        .await
        .unwrap()
        .id;

    harness
        .wallet
        .deposit(
            &authorized(&harness.token),
            &pb::DepositRequest {
                idempotency_key: "deposit-1".to_owned(),
                wallet_id: from.to_string(),
                amount: Some(pb::Money {
                    amount_minor: 1000,
                    currency: "USD".to_owned(),
                }),
            },
        )
        .await
        .unwrap();

    let transfer = pb::TransferRequest {
        idempotency_key: "transfer-1".to_owned(),
        from_wallet_id: from.to_string(),
        to_wallet_id: to.to_string(),
        amount: Some(pb::Money {
            amount_minor: 300,
            currency: "USD".to_owned(),
        }),
    };
    let first = harness
        .wallet
        .transfer(&authorized(&harness.token), &transfer)
        .await
        .unwrap();
    let replay = harness
        .wallet
        .transfer(&authorized(&harness.token), &transfer)
        .await
        .unwrap();
    assert_eq!(replay.transaction_id, first.transaction_id);
    assert_eq!(replay.from_wallet_id, from.to_string());
    assert_eq!(replay.to_wallet_id, to.to_string());

    let balance = harness
        .wallet
        .get_balance(
            &authorized(&harness.token),
            &pb::GetBalanceRequest {
                wallet_id: from.to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(balance.balance.unwrap().amount_minor, 700);

    let broke = harness
        .wallet
        .transfer(
            &authorized(&harness.token),
            &pb::TransferRequest {
                idempotency_key: "transfer-2".to_owned(),
                from_wallet_id: from.to_string(),
                to_wallet_id: to.to_string(),
                amount: Some(pb::Money {
                    amount_minor: 5_000,
                    currency: "USD".to_owned(),
                }),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(broke.code, 422);
    assert!(
        broke.detail.contains("insufficient funds"),
        "{}",
        broke.detail
    );

    let no_key = harness
        .wallet
        .deposit(
            &authorized(&harness.token),
            &pb::DepositRequest {
                idempotency_key: String::new(),
                wallet_id: from.to_string(),
                amount: Some(pb::Money {
                    amount_minor: 100,
                    currency: "USD".to_owned(),
                }),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(no_key.code, 422);
    assert_eq!(no_key.detail, "invalid input: idempotency_key");

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_holds_capture_and_describe_wallets() {
    let Some(database) = TestSchema::new("holds").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;

    let usd = harness
        .wallet
        .create_wallet(
            &authorized(&harness.token),
            &pb::CreateWalletRequest {
                currency: "USD".to_owned(),
            },
        )
        .await
        .unwrap()
        .wallet
        .unwrap()
        .id;
    let destination = wallet_service(&database.pool)
        .create_wallet(&Uuid::new_v4().to_string(), "USD")
        .await
        .unwrap()
        .id;

    harness
        .wallet
        .deposit(
            &authorized(&harness.token),
            &pb::DepositRequest {
                idempotency_key: "deposit-hold".to_owned(),
                wallet_id: usd.clone(),
                amount: Some(pb::Money {
                    amount_minor: 10_000,
                    currency: "USD".to_owned(),
                }),
            },
        )
        .await
        .unwrap();

    let hold = harness
        .holds
        .hold(
            &anonymous(),
            &pb::HoldRequest {
                hold_id: Uuid::new_v4().to_string(),
                owner_id: harness.user.to_string(),
                wallet_id: usd.clone(),
                amount: Some(pb::Money {
                    amount_minor: 3_000,
                    currency: "USD".to_owned(),
                }),
            },
        )
        .await
        .unwrap()
        .hold
        .unwrap();
    assert_eq!(hold.status, "held");
    assert_eq!(hold.wallet_id, usd);

    let captured = harness
        .holds
        .capture(
            &anonymous(),
            &pb::CaptureRequest {
                hold_id: hold.id.clone(),
                to_wallet_id: destination.to_string(),
            },
        )
        .await
        .unwrap()
        .hold
        .unwrap();
    assert_eq!(captured.status, "captured");

    let described = harness
        .holds
        .describe_wallet(
            &anonymous(),
            &pb::DescribeWalletRequest {
                wallet_id: usd.clone(),
            },
        )
        .await
        .unwrap()
        .wallet
        .unwrap();
    assert_eq!(described.id, usd);

    let balance = harness
        .wallet
        .get_balance(
            &authorized(&harness.token),
            &pb::GetBalanceRequest {
                wallet_id: usd.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(balance.balance.unwrap().amount_minor, 7_000);

    let released = harness
        .holds
        .release(
            &anonymous(),
            &pb::ReleaseRequest {
                hold_id: hold.id.clone(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(released.code, 422);
    assert!(
        released
            .detail
            .contains("hold was already captured or released"),
        "{}",
        released.detail
    );

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_unary_handlers_return_request_id_response_metadata() {
    let Some(database) = TestSchema::new("metadata").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;

    let mut ctx = authorized(&harness.token);
    ctx.set_value("x-request-id", "grpc-req-1");
    let created = harness
        .wallet
        .create_wallet(
            &ctx,
            &pb::CreateWalletRequest {
                currency: "USD".to_owned(),
            },
        )
        .await
        .unwrap()
        .wallet
        .unwrap();
    assert_eq!(
        ctx.response_value("x-request-id").as_deref(),
        Some("grpc-req-1")
    );

    let mut missing = anonymous();
    missing.set_value("x-request-id", "grpc-req-2");
    let error = harness
        .wallet
        .get_wallet(
            &missing,
            &pb::GetWalletRequest {
                wallet_id: created.id,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, 401);
    assert_eq!(
        missing.response_value("x-request-id").as_deref(),
        Some("grpc-req-2")
    );

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}
