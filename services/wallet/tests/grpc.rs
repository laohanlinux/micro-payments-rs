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
use payments_shared::{
    db::migrations,
    money::provider::Static,
    platform::{
        authn::Verifier,
        errors::ErrorCode,
        idempotency::{REPLAYED_HEADER, Store as KeyStore},
        rpc,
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
use wallet::{
    self,
    domain::{Service as WalletService, Store as WalletStore},
    handler::{HoldServiceClient, WalletServiceClient, pb},
};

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
    let service_value = wallet_service(pool);
    wallet::handler::wallet_service::register(
        service.server(),
        service_value.clone(),
        KeyStore::new(pool.clone()),
        verifier,
    )
    .unwrap();
    wallet::handler::hold_service::register(service.server(), service_value).unwrap();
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

    let unknown = rpc::check(
        harness
            .wallet
            .get_wallet(
                &authorized(&harness.token),
                &pb::GetWalletRequest {
                    wallet_id: "not-a-uuid".to_owned(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(unknown.status(), 422);
    assert_eq!(unknown.code(), ErrorCode::InvalidInput.code());
    assert_eq!(unknown.fields().unwrap()["wallet_id"], "must be a UUID");

    let missing = rpc::check(
        harness
            .wallet
            .get_wallet(
                &anonymous(),
                &pb::GetWalletRequest {
                    wallet_id: wallet_id.clone(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(missing.status(), 401);
    assert_eq!(missing.code(), ErrorCode::Unauthenticated.code());
    assert_eq!(missing.message(), "unauthenticated: missing bearer token");

    let absent = rpc::check(
        harness
            .wallet
            .get_wallet(
                &authorized(&harness.token),
                &pb::GetWalletRequest {
                    wallet_id: Uuid::new_v4().to_string(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(absent.status(), 404);
    assert_eq!(absent.code(), ErrorCode::NotFound.code());
    assert_eq!(absent.message(), "wallet not found");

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

    let broke = rpc::check(
        harness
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
            .await,
    )
    .unwrap_err();
    assert_eq!(broke.status(), 422);
    assert_eq!(broke.code(), ErrorCode::InsufficientFunds.code());
    assert!(
        broke.message().contains("insufficient funds"),
        "{}",
        broke.message()
    );

    let no_key = rpc::check(
        harness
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
            .await,
    )
    .unwrap_err();
    assert_eq!(no_key.status(), 422);
    assert_eq!(no_key.code(), ErrorCode::InvalidInput.code());
    assert_eq!(
        no_key.fields().unwrap()["idempotency_key"],
        "must be 1 to 255 characters"
    );

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_deposit_cannot_credit_another_users_wallet() {
    let Some(database) = TestSchema::new("deposit_owner").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;
    let service = wallet_service(&database.pool);
    let foreign = service
        .create_wallet(&Uuid::new_v4().to_string(), "USD")
        .await
        .unwrap()
        .id;

    let error = rpc::check(
        harness
            .wallet
            .deposit(
                &authorized(&harness.token),
                &pb::DepositRequest {
                    idempotency_key: "foreign-deposit".to_owned(),
                    wallet_id: foreign.to_string(),
                    amount: Some(pb::Money {
                        amount_minor: 1_000,
                        currency: "USD".to_owned(),
                    }),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(error.status(), 404);
    assert_eq!(error.code(), ErrorCode::NotFound.code());
    assert_eq!(error.message(), "wallet not found");
    assert_eq!(service.balance(foreign).await.unwrap().balance, 0);

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_transfer_cannot_debit_another_users_wallet() {
    let Some(database) = TestSchema::new("transfer_owner").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;
    let service = wallet_service(&database.pool);
    let victim = service
        .create_wallet(&Uuid::new_v4().to_string(), "USD")
        .await
        .unwrap()
        .id;
    service
        .deposit(
            victim,
            wallet::domain::Money {
                amount: 5_000,
                currency: "USD".to_owned(),
            },
        )
        .await
        .unwrap();
    let attacker = service
        .create_wallet(&harness.user.to_string(), "USD")
        .await
        .unwrap()
        .id;

    let error = rpc::check(
        harness
            .wallet
            .transfer(
                &authorized(&harness.token),
                &pb::TransferRequest {
                    idempotency_key: "foreign-transfer".to_owned(),
                    from_wallet_id: victim.to_string(),
                    to_wallet_id: attacker.to_string(),
                    amount: Some(pb::Money {
                        amount_minor: 1_000,
                        currency: "USD".to_owned(),
                    }),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(error.status(), 422);
    assert_eq!(error.code(), ErrorCode::InvalidInput.code());
    assert_eq!(error.fields().unwrap()["from"], "no such wallet");
    assert_eq!(service.balance(victim).await.unwrap().balance, 5_000);
    assert_eq!(service.balance(attacker).await.unwrap().balance, 0);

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

    let released = rpc::check(
        harness
            .holds
            .release(
                &anonymous(),
                &pb::ReleaseRequest {
                    hold_id: hold.id.clone(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(released.status(), 422);
    assert_eq!(released.code(), ErrorCode::HoldSettled.code());
    assert!(
        released
            .message()
            .contains("hold was already captured or released"),
        "{}",
        released.message()
    );

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_hold_retry_returns_existing_hold_after_wallet_freeze() {
    let Some(database) = TestSchema::new("hold_freeze").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;
    let service = wallet_service(&database.pool);
    let wallet = service
        .create_wallet(&harness.user.to_string(), "USD")
        .await
        .unwrap()
        .id;
    service
        .deposit(
            wallet,
            wallet::domain::Money {
                amount: 1_000,
                currency: "USD".to_owned(),
            },
        )
        .await
        .unwrap();

    let request = pb::HoldRequest {
        hold_id: Uuid::new_v4().to_string(),
        owner_id: harness.user.to_string(),
        wallet_id: wallet.to_string(),
        amount: Some(pb::Money {
            amount_minor: 300,
            currency: "USD".to_owned(),
        }),
    };
    let first = harness
        .holds
        .hold(&anonymous(), &request)
        .await
        .unwrap()
        .hold
        .unwrap();
    assert_eq!(first.status, "held");
    assert_eq!(service.balance(wallet).await.unwrap().balance, 700);

    sqlx::query("UPDATE accounts SET frozen = true WHERE id = $1")
        .bind(wallet)
        .execute(&database.pool)
        .await
        .unwrap();

    let retried = harness
        .holds
        .hold(&anonymous(), &request)
        .await
        .unwrap()
        .hold
        .unwrap();
    assert_eq!(retried.id, request.hold_id);
    assert_eq!(retried.status, "held");
    assert_eq!(service.balance(wallet).await.unwrap().balance, 700);

    let fresh = rpc::check(
        harness
            .holds
            .hold(
                &anonymous(),
                &pb::HoldRequest {
                    hold_id: Uuid::new_v4().to_string(),
                    ..request.clone()
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(fresh.code(), ErrorCode::WalletFrozen.code());
    assert_eq!(service.balance(wallet).await.unwrap().balance, 700);

    let conflict = rpc::check(
        harness
            .holds
            .hold(
                &anonymous(),
                &pb::HoldRequest {
                    amount: Some(pb::Money {
                        amount_minor: 400,
                        currency: "USD".to_owned(),
                    }),
                    ..request
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(conflict.code(), ErrorCode::Conflict.code());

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
    let error = rpc::check(
        harness
            .wallet
            .get_wallet(
                &missing,
                &pb::GetWalletRequest {
                    wallet_id: created.id,
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(error.status(), 401);
    assert_eq!(
        missing.response_value("x-request-id").as_deref(),
        Some("grpc-req-2")
    );

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_entries_and_statements_round_trip() {
    let Some(database) = TestSchema::new("ledger").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;

    let wallet_id = harness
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

    for (key, amount) in [("deposit-1", 1000), ("deposit-2", 500)] {
        harness
            .wallet
            .deposit(
                &authorized(&harness.token),
                &pb::DepositRequest {
                    idempotency_key: key.to_owned(),
                    wallet_id: wallet_id.clone(),
                    amount: Some(pb::Money {
                        amount_minor: amount,
                        currency: "USD".to_owned(),
                    }),
                },
            )
            .await
            .unwrap();
    }

    let first = harness
        .wallet
        .list_entries(
            &authorized(&harness.token),
            &pb::ListEntriesRequest {
                wallet_id: wallet_id.clone(),
                cursor: String::new(),
                limit: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(first.entries.len(), 1);
    assert_eq!(first.entries[0].direction, "credit");
    assert_eq!(first.entries[0].amount.as_ref().unwrap().amount_minor, 500);
    assert!(!first.next_cursor.is_empty());

    let second = harness
        .wallet
        .list_entries(
            &authorized(&harness.token),
            &pb::ListEntriesRequest {
                wallet_id: wallet_id.clone(),
                cursor: first.next_cursor,
                limit: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(second.entries.len(), 1);
    assert_eq!(
        second.entries[0].amount.as_ref().unwrap().amount_minor,
        1000
    );
    assert!(second.next_cursor.is_empty());

    let today = Utc::now().date_naive().to_string();
    let statement = harness
        .wallet
        .get_statement(
            &authorized(&harness.token),
            &pb::GetStatementRequest {
                wallet_id: wallet_id.clone(),
                from: today.clone(),
                to: today,
            },
        )
        .await
        .unwrap();
    assert_eq!(statement.lines.len(), 2);
    assert_eq!(statement.lines[0].amount_minor, 1000);
    assert_eq!(statement.lines[0].balance_minor, 1000);
    assert_eq!(statement.lines[1].amount_minor, 500);
    assert_eq!(statement.lines[1].balance_minor, 1500);

    let invalid = rpc::check(
        harness
            .wallet
            .get_statement(
                &authorized(&harness.token),
                &pb::GetStatementRequest {
                    wallet_id,
                    from: "2026-12-19".to_owned(),
                    to: "2026-12-18".to_owned(),
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(invalid.status(), 422);
    assert_eq!(invalid.code(), ErrorCode::InvalidInput.code());
    assert_eq!(
        invalid.fields().unwrap()["to"],
        "must be on or after from, and at most a year later"
    );

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_quotes_and_conversions_are_idempotent() {
    let Some(database) = TestSchema::new("fx").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;
    let service = wallet_service(&database.pool);
    let usd = service
        .create_wallet(&harness.user.to_string(), "USD")
        .await
        .unwrap()
        .id;
    let eur = service
        .create_wallet(&harness.user.to_string(), "EUR")
        .await
        .unwrap()
        .id;
    service
        .deposit(
            usd,
            wallet::domain::Money {
                amount: 20_000,
                currency: "USD".to_owned(),
            },
        )
        .await
        .unwrap();

    let quote = harness
        .wallet
        .quote(
            &authorized(&harness.token),
            &pb::QuoteRequest {
                from_currency: "USD".to_owned(),
                to_currency: "EUR".to_owned(),
                sell_amount_minor: 10_000,
                buy_amount_minor: 0,
            },
        )
        .await
        .unwrap()
        .quote
        .unwrap();
    assert_eq!(quote.rate, "0.9215");
    assert_eq!(quote.sell.as_ref().unwrap().amount_minor, 10_000);
    assert_eq!(quote.buy.as_ref().unwrap().amount_minor, 9_215);
    assert_eq!(quote.fee.as_ref().unwrap().amount_minor, 50);
    assert!(quote.transaction_id.is_empty());

    let convert = pb::ConvertRequest {
        idempotency_key: "convert-1".to_owned(),
        quote_id: quote.id,
    };
    let first_ctx = authorized(&harness.token);
    let first = harness
        .wallet
        .convert(&first_ctx, &convert)
        .await
        .unwrap()
        .quote
        .unwrap();
    assert!(!first.transaction_id.is_empty());
    assert!(first_ctx.response_value(REPLAYED_HEADER).is_none());

    let replay_ctx = authorized(&harness.token);
    let replay = harness
        .wallet
        .convert(&replay_ctx, &convert)
        .await
        .unwrap()
        .quote
        .unwrap();
    assert_eq!(replay.transaction_id, first.transaction_id);
    assert_eq!(
        replay_ctx.response_value(REPLAYED_HEADER).as_deref(),
        Some("true")
    );

    let usd_balance = harness
        .wallet
        .get_balance(
            &authorized(&harness.token),
            &pb::GetBalanceRequest {
                wallet_id: usd.to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(usd_balance.balance.unwrap().amount_minor, 9_950);
    let eur_balance = harness
        .wallet
        .get_balance(
            &authorized(&harness.token),
            &pb::GetBalanceRequest {
                wallet_id: eur.to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(eur_balance.balance.unwrap().amount_minor, 9_215);

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn grpc_list_conversions_is_scoped_and_paginated() {
    let Some(database) = TestSchema::new("fx-history").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let harness = start(&database.pool).await;
    let service = wallet_service(&database.pool);
    let usd = service
        .create_wallet(&harness.user.to_string(), "USD")
        .await
        .unwrap()
        .id;
    service
        .create_wallet(&harness.user.to_string(), "EUR")
        .await
        .unwrap();
    service
        .deposit(
            usd,
            wallet::domain::Money {
                amount: 100_000,
                currency: "USD".to_owned(),
            },
        )
        .await
        .unwrap();

    let mut converted = Vec::new();
    for (index, amount) in [10_000, 20_000].into_iter().enumerate() {
        let quote = harness
            .wallet
            .quote(
                &authorized(&harness.token),
                &pb::QuoteRequest {
                    from_currency: "USD".to_owned(),
                    to_currency: "EUR".to_owned(),
                    sell_amount_minor: amount,
                    buy_amount_minor: 0,
                },
            )
            .await
            .unwrap()
            .quote
            .unwrap();
        let used = harness
            .wallet
            .convert(
                &authorized(&harness.token),
                &pb::ConvertRequest {
                    idempotency_key: format!("history-convert-{index}"),
                    quote_id: quote.id.clone(),
                },
            )
            .await
            .unwrap()
            .quote
            .unwrap();
        converted.push((quote.id, used.transaction_id));
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    let other = Uuid::new_v4();
    let other_usd = service
        .create_wallet(&other.to_string(), "USD")
        .await
        .unwrap()
        .id;
    service
        .create_wallet(&other.to_string(), "EUR")
        .await
        .unwrap();
    service
        .deposit(
            other_usd,
            wallet::domain::Money {
                amount: 20_000,
                currency: "USD".to_owned(),
            },
        )
        .await
        .unwrap();
    let other_quote = service
        .quote(
            other,
            wallet::domain::service::QuoteRequest {
                from: "USD".to_owned(),
                to: "EUR".to_owned(),
                sell_amount: 5_000,
                buy_amount: 0,
            },
        )
        .await
        .unwrap();
    let other_tx = service
        .convert(other, other_quote.id)
        .await
        .unwrap()
        .transaction_id
        .unwrap();

    let anonymous_error = rpc::check(
        harness
            .wallet
            .list_conversions(
                &anonymous(),
                &pb::ListConversionsRequest {
                    cursor: String::new(),
                    limit: 20,
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(anonymous_error.status(), 401);

    let first = harness
        .wallet
        .list_conversions(
            &authorized(&harness.token),
            &pb::ListConversionsRequest {
                cursor: String::new(),
                limit: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(first.conversions.len(), 1);
    assert!(!first.next_cursor.is_empty());
    let newest = &first.conversions[0];
    assert_eq!(newest.transaction_id, converted[1].1);
    assert_eq!(newest.quote_id, converted[1].0);
    assert_eq!(newest.status, "completed");
    assert_eq!(newest.rate, "0.9215");
    assert_eq!(newest.sell.as_ref().unwrap().amount_minor, 20_000);
    assert_eq!(newest.sell.as_ref().unwrap().currency, "USD");
    assert_eq!(newest.buy.as_ref().unwrap().amount_minor, 18_430);
    assert_eq!(newest.buy.as_ref().unwrap().currency, "EUR");
    assert_eq!(newest.fee.as_ref().unwrap().amount_minor, 100);
    assert!(newest.create_time.is_some());

    let second = harness
        .wallet
        .list_conversions(
            &authorized(&harness.token),
            &pb::ListConversionsRequest {
                cursor: first.next_cursor,
                limit: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(second.conversions.len(), 1);
    assert!(second.next_cursor.is_empty());
    assert_eq!(second.conversions[0].transaction_id, converted[0].1);
    assert_ne!(second.conversions[0].transaction_id, other_tx.to_string());

    let bad_cursor = rpc::check(
        harness
            .wallet
            .list_conversions(
                &authorized(&harness.token),
                &pb::ListConversionsRequest {
                    cursor: "not a cursor".to_owned(),
                    limit: 10,
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(bad_cursor.status(), 422);
    assert_eq!(bad_cursor.code(), ErrorCode::InvalidInput.code());
    assert_eq!(bad_cursor.fields().unwrap()["cursor"], "invalid cursor");

    let bad_limit = rpc::check(
        harness
            .wallet
            .list_conversions(
                &authorized(&harness.token),
                &pb::ListConversionsRequest {
                    cursor: String::new(),
                    limit: 101,
                },
            )
            .await,
    )
    .unwrap_err();
    assert_eq!(bad_limit.status(), 422);
    assert_eq!(bad_limit.code(), ErrorCode::InvalidInput.code());
    assert_eq!(
        bad_limit.fields().unwrap()["limit"],
        "must be between 1 and 100"
    );

    harness.service.stop().await.unwrap();
    database.cleanup().await;
}
