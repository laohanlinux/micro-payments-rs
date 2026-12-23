//! Wallet service coverage: config, ledger rules, holds, FX, and reports.

use std::{
    collections::BTreeMap,
    str::FromStr as _,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::{Duration as ChronoDuration, TimeZone as _, Utc};
use payments_shared::{
    db::migrations,
    money::provider::Static,
    platform::{ErrorCode, config::Env},
};
use serde_json::{Value, json};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::sync::watch;
use uuid::Uuid;
use wallet::{
    self, MAX_AMOUNT, Money, Service, Store,
    config::{self, LogFormat},
    dao::{
        AccountKind, BalanceBeforeParams, CreateAccountParams, CreateEntryParams, CreateHoldParams,
        CreateQuoteParams, EntryDirection, GetSystemAccountParams, GetWalletByCurrencyParams,
        HoldStatus, ListEntriesByAccountParams, LockQuoteParams, SettleHoldParams,
        StatementPageParams, UseQuoteParams,
    },
    domain::{
        model::{
            NewTransaction, PostedTransaction, Posting, STATEMENT_HEADER, StatementLine,
            TransactionDescription,
        },
        service::{QuoteRequest, SETTLEMENT_ACCOUNT},
    },
    jobs::{Elector, Job, Runner},
};

const ADMIN_SETUP_LOCK: i64 = 0x6d69_6372_6f5f_7464;
const RATES: &str = r#"{"USD/EUR":"0.9215","EUR/USD":"1.0852","USD/GBP":"0.7893","GBP/USD":"1.2669","USD/JPY":"151.37","JPY/USD":"0.0066063","JPY/EUR":"0.0060879","EUR/JPY":"164.26"}"#;

fn service(pool: &PgPool) -> Service {
    Service::new(Store::new(pool.clone())).with_fx(
        Arc::new(Static::from_json(RATES).unwrap()),
        Duration::from_secs(60),
        50,
    )
}

fn plain_service(pool: &PgPool) -> Service {
    Service::new(Store::new(pool.clone()))
}

async fn open_wallet(service: &Service, owner: Uuid, currency: &str) -> Uuid {
    service
        .create_wallet(&owner.to_string(), currency)
        .await
        .unwrap()
        .id
}

fn usd_money(amount: i64) -> Money {
    Money {
        amount,
        currency: "USD".to_owned(),
    }
}

fn price_quote(from: &str, to: &str, sell: i64, buy: i64) -> QuoteRequest {
    QuoteRequest {
        from: from.to_owned(),
        to: to.to_owned(),
        sell_amount: sell,
        buy_amount: buy,
    }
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
            "micro_payments_wallet_{prefix}_{}_{}",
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

// ---------- config ----------

#[test]
fn config_has_the_go_defaults() {
    let vars = BTreeMap::from([
        (
            "WALLET_DATABASE_URL".to_owned(),
            "postgres://localhost/wallet".to_owned(),
        ),
        (
            "WALLET_AUTH_PUBLIC_KEY_FILE".to_owned(),
            "key.pem".to_owned(),
        ),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let config = config::load(&mut env).unwrap();

    assert_eq!(config.http_addr, ":8081");
    assert_eq!(config.grpc_addr, ":9081");
    assert_eq!(config.internal_addr, ":9091");
    assert_eq!(config.db_max_conns, 10);
    assert_eq!(config.db_report_conns, 2);
    assert_eq!(config.nats_replicas, 1);
    assert_eq!(config.fx_quote_ttl, Duration::from_secs(30));
    assert_eq!(config.fx_fee_bps, 50);
    assert_eq!(config.reconcile_every, Duration::from_secs(24 * 60 * 60));
    assert_eq!(config.reconcile_at, Duration::from_secs(2 * 60 * 60));
    assert_eq!(config.redis_url, "redis://localhost:6379/0");
    assert_eq!(config.log_format, LogFormat::Text);
}

#[test]
fn config_reports_every_invalid_value() {
    let vars = BTreeMap::from([
        (
            "WALLET_DATABASE_URL".to_owned(),
            "postgres://localhost/wallet".to_owned(),
        ),
        (
            "WALLET_AUTH_PUBLIC_KEY_FILE".to_owned(),
            "key.pem".to_owned(),
        ),
        ("WALLET_DB_MAX_CONNS".to_owned(), "500".to_owned()),
        ("WALLET_NATS_REPLICAS".to_owned(), "9".to_owned()),
        ("WALLET_FX_FEE_BPS".to_owned(), "2000".to_owned()),
        ("WALLET_RECONCILE_EVERY".to_owned(), "0s".to_owned()),
        ("LOG_LEVEL".to_owned(), "verbose".to_owned()),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    let error = match config::load(&mut env) {
        Ok(_) => panic!("the configuration should be refused"),
        Err(error) => error,
    };
    let message = error.to_string();
    for key in [
        "WALLET_DB_MAX_CONNS:",
        "WALLET_NATS_REPLICAS:",
        "WALLET_FX_FEE_BPS:",
        "WALLET_RECONCILE_EVERY:",
        "LOG_LEVEL:",
    ] {
        assert!(message.contains(key), "{message:?} does not mention {key}");
    }
}

// ---------- statement formatting ----------

#[test]
fn statement_records_format_like_go() {
    assert_eq!(
        STATEMENT_HEADER,
        [
            "date",
            "description",
            "amount",
            "balance",
            "currency",
            "transaction_id"
        ]
    );

    let cases = [
        ("deposit", 1500, "USD", "deposit | 15.00 | 25.00"),
        ("hold", -5, "USD", "hold | -0.05 | 9.95"),
        ("deposit", 1500, "JPY", "deposit | 1500 | 2500"),
        ("deposit", 1500, "KWD", "deposit | 1.500 | 2.500"),
        (
            r#"=HYPERLINK("https://evil.example","Refund")"#,
            100,
            "USD",
            r#"'=HYPERLINK("https://evil.example","Refund") | 1.00 | 11.00"#,
        ),
        ("+1 555 0100", 100, "USD", "'+1 555 0100 | 1.00 | 11.00"),
        ("-2+3", 100, "USD", "'-2+3 | 1.00 | 11.00"),
        ("@SUM(A1:A9)", 100, "USD", "'@SUM(A1:A9) | 1.00 | 11.00"),
        ("\t=1+1", 100, "USD", "'\t=1+1 | 1.00 | 11.00"),
        ("rent = 500", 100, "USD", "rent = 500 | 1.00 | 11.00"),
    ];
    for (description, amount, currency, want) in cases {
        let line = StatementLine {
            posted_at: Utc.timestamp_opt(0, 0).unwrap(),
            transaction_id: Uuid::nil(),
            description: description.to_owned(),
            amount,
            balance: 1000 + amount,
            currency: currency.to_owned(),
        };
        let record = line.record().unwrap();
        assert_eq!(record.len(), 6);
        assert_eq!(record[1..4].join(" | "), want, "{description:?}");
    }

    let unknown = StatementLine {
        posted_at: Utc.timestamp_opt(0, 0).unwrap(),
        transaction_id: Uuid::nil(),
        description: "deposit".to_owned(),
        amount: 1,
        balance: 1,
        currency: "XYZ".to_owned(),
    };
    assert!(unknown.record().is_err());
}

#[test]
fn transaction_descriptions_keep_their_stored_text() {
    let cases = [
        (TransactionDescription::Deposit, "deposit"),
        (TransactionDescription::Transfer, "transfer"),
        (TransactionDescription::Hold, "hold"),
        (TransactionDescription::HoldCaptured, "hold captured"),
        (TransactionDescription::HoldReleased, "hold released"),
        (TransactionDescription::FxConversion, "fx conversion"),
    ];
    for (description, expected) in cases {
        assert_eq!(description.as_str(), expected);
    }
    assert_eq!(
        TransactionDescription::from(HoldStatus::Held),
        TransactionDescription::Hold
    );
    assert_eq!(
        TransactionDescription::from(HoldStatus::Captured),
        TransactionDescription::HoldCaptured
    );
    assert_eq!(
        TransactionDescription::from(HoldStatus::Released),
        TransactionDescription::HoldReleased
    );
}

// ---------- service rules ----------

#[tokio::test]
async fn create_wallet_validates_and_enforces_one_per_currency() {
    let Some(database) = TestSchema::new("create").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let owner = Uuid::new_v4();

    let account = service
        .create_wallet(&owner.to_string(), "USD")
        .await
        .unwrap();
    assert_eq!(account.currency, "USD");
    assert_eq!(account.owner_id, Some(owner));
    assert!(!account.frozen);

    let duplicate = service
        .create_wallet(&owner.to_string(), "USD")
        .await
        .unwrap_err();
    assert_eq!(duplicate.status(), 409);
    assert_eq!(
        duplicate.message(),
        "conflict: owner already has a wallet in USD"
    );

    let unsupported = service
        .create_wallet(&owner.to_string(), "CHF")
        .await
        .unwrap_err();
    assert_eq!(unsupported.status(), 422);
    assert_eq!(
        unsupported.fields().unwrap()["currency"],
        "unsupported currency"
    );

    let invalid = service
        .create_wallet("not-a-uuid", "usd")
        .await
        .unwrap_err();
    assert_eq!(invalid.status(), 422);
    assert!(invalid.fields().unwrap().contains_key("owner_id"));
    assert!(invalid.fields().unwrap().contains_key("currency"));

    database.cleanup().await;
}

#[tokio::test]
async fn deposits_are_balanced_and_emit_an_event() {
    let Some(database) = TestSchema::new("deposit").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let owner = Uuid::new_v4();
    let wallet = open_wallet(&service, owner, "USD").await;
    assert_eq!(service.balance(wallet).await.unwrap().balance, 0);

    let posted = service.deposit(wallet, usd_money(1050)).await.unwrap();
    assert_eq!(posted.entries.len(), 2);
    assert_eq!(service.balance(wallet).await.unwrap().balance, 1050);

    let types: Vec<String> = sqlx::query_scalar("SELECT payload->>'type' FROM outbox ORDER BY seq")
        .fetch_all(&database.pool)
        .await
        .unwrap();
    assert_eq!(
        types,
        ["wallet.wallet.created.v1", "wallet.deposit.completed.v1"]
    );
    let amount: i64 = sqlx::query_scalar(
        "SELECT (payload->'data'->>'amount')::bigint FROM outbox WHERE payload->>'type' = 'wallet.deposit.completed.v1'",
    )
    .fetch_one(&database.pool)
    .await
    .unwrap();
    assert_eq!(amount, 1050);

    let error = service.deposit(wallet, usd_money(0)).await.unwrap_err();
    assert_eq!(error.code(), ErrorCode::InvalidInput.code());
    let error = service
        .deposit(
            wallet,
            Money {
                amount: MAX_AMOUNT + 1,
                currency: "USD".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.fields().unwrap()["amount"],
        format!("must be at most {MAX_AMOUNT}")
    );
    let error = service
        .deposit(
            wallet,
            Money {
                amount: 100,
                currency: "EUR".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(error.fields().unwrap().contains_key("currency"));

    database.cleanup().await;
}

#[tokio::test]
async fn transfers_move_money_between_wallets_in_the_same_currency() {
    let Some(database) = TestSchema::new("transfer").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let from = open_wallet(&service, alice, "USD").await;
    let to = open_wallet(&service, bob, "USD").await;
    service.deposit(from, usd_money(1000)).await.unwrap();

    let transfer = service
        .transfer(&from.to_string(), &to.to_string(), usd_money(300))
        .await
        .unwrap();
    assert_eq!(transfer.from, from);
    assert_eq!(transfer.to, to);
    assert_eq!(service.balance(from).await.unwrap().balance, 700);
    assert_eq!(service.balance(to).await.unwrap().balance, 300);

    let broke = service
        .transfer(&from.to_string(), &to.to_string(), usd_money(5000))
        .await
        .unwrap_err();
    assert_eq!(broke.code(), ErrorCode::InsufficientFunds.code());
    assert_eq!(broke.status(), 422);

    let same = service
        .transfer(&from.to_string(), &from.to_string(), usd_money(1))
        .await
        .unwrap_err();
    assert_eq!(same.fields().unwrap()["to"], "must be a different wallet");

    let eur_owner = Uuid::new_v4();
    let eur = open_wallet(&service, eur_owner, "EUR").await;
    let mismatch = service
        .transfer(&from.to_string(), &eur.to_string(), usd_money(1))
        .await
        .unwrap_err();
    assert_eq!(
        mismatch.fields().unwrap()["to"],
        "must be a USD wallet, like from"
    );

    let missing = service
        .transfer(&from.to_string(), &Uuid::new_v4().to_string(), usd_money(1))
        .await
        .unwrap_err();
    assert_eq!(missing.fields().unwrap()["to"], "no such wallet");

    database.cleanup().await;
}

#[tokio::test]
async fn a_frozen_wallet_cannot_send_or_receive() {
    let Some(database) = TestSchema::new("frozen").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let alice = Uuid::new_v4();
    let from = open_wallet(&service, alice, "USD").await;
    let to = open_wallet(&service, Uuid::new_v4(), "USD").await;
    service.deposit(from, usd_money(1000)).await.unwrap();
    sqlx::query("UPDATE accounts SET frozen = true WHERE id = $1")
        .bind(from)
        .execute(&database.pool)
        .await
        .unwrap();

    let error = service.deposit(from, usd_money(10)).await.unwrap_err();
    assert_eq!(error.code(), ErrorCode::WalletFrozen.code());
    let error = service
        .transfer(&from.to_string(), &to.to_string(), usd_money(10))
        .await
        .unwrap_err();
    assert_eq!(error.code(), ErrorCode::WalletFrozen.code());

    sqlx::query("UPDATE accounts SET frozen = true WHERE id = $1")
        .bind(to)
        .execute(&database.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE accounts SET frozen = false WHERE id = $1")
        .bind(from)
        .execute(&database.pool)
        .await
        .unwrap();
    let error = service
        .transfer(&from.to_string(), &to.to_string(), usd_money(10))
        .await
        .unwrap_err();
    assert_eq!(error.code(), ErrorCode::WalletFrozen.code());

    database.cleanup().await;
}

#[tokio::test]
async fn holds_are_idempotent_and_settle_once() {
    let Some(database) = TestSchema::new("holds").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let alice_wallet = open_wallet(&service, alice, "USD").await;
    let destination = open_wallet(&service, bob, "USD").await;
    service
        .deposit(alice_wallet, usd_money(1000))
        .await
        .unwrap();

    let hold_id = Uuid::new_v4();
    let hold = service
        .hold(hold_id, alice_wallet, usd_money(300))
        .await
        .unwrap();
    assert_eq!(hold.status, HoldStatus::Held);
    assert_eq!(service.balance(alice_wallet).await.unwrap().balance, 700);

    let again = service
        .hold(hold_id, alice_wallet, usd_money(300))
        .await
        .unwrap();
    assert_eq!(again.id, hold.id);
    let different = service
        .hold(hold_id, alice_wallet, usd_money(400))
        .await
        .unwrap_err();
    assert_eq!(different.status(), 409);

    let captured = service.capture(hold_id, destination).await.unwrap();
    assert_eq!(captured.status, HoldStatus::Captured);
    assert_eq!(service.balance(destination).await.unwrap().balance, 300);
    let repeat = service.capture(hold_id, destination).await.unwrap();
    assert_eq!(repeat.status, HoldStatus::Captured);

    let released = service.release(Uuid::new_v4()).await.unwrap_err();
    assert_eq!(released.code(), ErrorCode::NotFound.code());
    let settled = service.release(hold_id).await.unwrap_err();
    assert_eq!(settled.code(), ErrorCode::HoldSettled.code());

    let second = Uuid::new_v4();
    service
        .hold(second, alice_wallet, usd_money(200))
        .await
        .unwrap();
    assert_eq!(service.balance(alice_wallet).await.unwrap().balance, 500);
    let released = service.release(second).await.unwrap();
    assert_eq!(released.status, HoldStatus::Released);
    assert_eq!(service.balance(alice_wallet).await.unwrap().balance, 700);

    database.cleanup().await;
}

#[tokio::test]
async fn overdrawing_a_hold_is_refused() {
    let Some(database) = TestSchema::new("hold-overdraw").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let wallet = open_wallet(&service, Uuid::new_v4(), "USD").await;
    service.deposit(wallet, usd_money(100)).await.unwrap();

    let error = service
        .hold(Uuid::new_v4(), wallet, usd_money(500))
        .await
        .unwrap_err();
    assert_eq!(error.code(), ErrorCode::InsufficientFunds.code());
    assert_eq!(service.balance(wallet).await.unwrap().balance, 100);

    database.cleanup().await;
}

#[tokio::test]
async fn entries_page_newest_first_with_a_cursor() {
    let Some(database) = TestSchema::new("entries").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let wallet = open_wallet(&service, Uuid::new_v4(), "USD").await;
    for amount in [10, 20, 30, 40, 50] {
        service.deposit(wallet, usd_money(amount)).await.unwrap();
    }

    let first = service.entries(wallet, "", 2).await.unwrap();
    assert_eq!(first.entries.len(), 2);
    assert_eq!(first.entries[0].amount, 50);
    assert_eq!(first.entries[1].amount, 40);
    assert!(!first.next_cursor.is_empty());

    let second = service
        .entries(wallet, &first.next_cursor, 2)
        .await
        .unwrap();
    assert_eq!(second.entries.len(), 2);
    assert_eq!(second.entries[0].amount, 30);
    assert_eq!(second.entries[1].amount, 20);

    let third = service
        .entries(wallet, &second.next_cursor, 2)
        .await
        .unwrap();
    assert_eq!(third.entries.len(), 1);
    assert!(third.next_cursor.is_empty());

    let bad = service
        .entries(wallet, "not a cursor", 2)
        .await
        .unwrap_err();
    assert_eq!(bad.fields().unwrap()["cursor"], "invalid cursor");
    let bad = service.entries(wallet, "", 0).await.unwrap_err();
    assert_eq!(bad.fields().unwrap()["limit"], "must be between 1 and 100");

    database.cleanup().await;
}

#[tokio::test]
async fn owners_only_see_their_own_wallets() {
    let Some(database) = TestSchema::new("owners").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let alice_wallet = open_wallet(&service, alice, "USD").await;
    let bob_wallet = open_wallet(&service, bob, "USD").await;

    assert!(service.as_user(alice).wallet(alice_wallet).await.is_ok());
    let hidden = service.as_user(alice).wallet(bob_wallet).await.unwrap_err();
    assert_eq!(hidden.code(), ErrorCode::NotFound.code());
    assert_eq!(hidden.message(), "wallet not found");

    let settlement = service
        .store()
        .system_account(SETTLEMENT_ACCOUNT, "USD")
        .await
        .unwrap();
    let system_hidden = service
        .as_user(alice)
        .wallet(settlement.id)
        .await
        .unwrap_err();
    assert_eq!(system_hidden.code(), ErrorCode::NotFound.code());

    service.deposit(alice_wallet, usd_money(100)).await.unwrap();
    let error = service
        .as_user(bob)
        .transfer(
            &alice_wallet.to_string(),
            &bob_wallet.to_string(),
            usd_money(10),
        )
        .await
        .unwrap_err();
    assert_eq!(error.fields().unwrap()["from"], "no such wallet");
    service
        .as_user(alice)
        .transfer(
            &alice_wallet.to_string(),
            &bob_wallet.to_string(),
            usd_money(10),
        )
        .await
        .unwrap();

    database.cleanup().await;
}

#[tokio::test]
async fn the_ledger_rejects_an_unbalanced_transaction() {
    let Some(database) = TestSchema::new("unbalanced").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let wallet = open_wallet(&service, Uuid::new_v4(), "USD").await;

    let result = service
        .store()
        .post_transaction(NewTransaction {
            description: TransactionDescription::Deposit,
            postings: vec![Posting {
                account_id: wallet,
                direction: wallet::domain::model::Direction::Debit,
                amount: 100,
                currency: "USD".to_owned(),
            }],
        })
        .await;
    let error = result.unwrap_err();
    assert_eq!(error.status(), 500);

    let transactions: i64 = sqlx::query_scalar("SELECT count(*) FROM transactions")
        .fetch_one(&database.pool)
        .await
        .unwrap();
    assert_eq!(transactions, 0);

    database.cleanup().await;
}

// ---------- FX ----------

#[tokio::test]
async fn a_quote_prices_a_sale_and_converts_both_currencies() {
    let Some(database) = TestSchema::new("fx-sale").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = service(&database.pool);
    let owner = Uuid::new_v4();
    let usd = open_wallet(&service, owner, "USD").await;
    let eur = open_wallet(&service, owner, "EUR").await;
    service.deposit(usd, usd_money(20_000)).await.unwrap();

    let quote = service
        .quote(owner, price_quote("USD", "EUR", 10_000, 0))
        .await
        .unwrap();
    assert_eq!(quote.sell_amount, 10_000);
    assert_eq!(quote.buy_amount, 9_215);
    assert_eq!(quote.fee, 50);
    assert_eq!(quote.rate.to_string(), "0.9215");
    assert!(quote.transaction_id.is_none());
    let json = serde_json::to_value(&quote).unwrap();
    assert_eq!(json["rate"], "0.9215");

    let used = service.convert(owner, quote.id).await.unwrap();
    assert!(used.transaction_id.is_some());
    assert_eq!(service.balance(usd).await.unwrap().balance, 9_950);
    assert_eq!(service.balance(eur).await.unwrap().balance, 9_215);

    let reused = service.convert(owner, quote.id).await.unwrap_err();
    assert_eq!(reused.code(), ErrorCode::QuoteUsed.code());

    let types: Vec<String> = sqlx::query_scalar("SELECT payload->>'type' FROM outbox ORDER BY seq")
        .fetch_all(&database.pool)
        .await
        .unwrap();
    assert!(types.contains(&"wallet.conversion.completed.v1".to_owned()));
    let data: Value = sqlx::query_scalar(
        "SELECT payload->'data' FROM outbox WHERE payload->>'type' = 'wallet.conversion.completed.v1'",
    )
    .fetch_one(&database.pool)
    .await
    .unwrap();
    assert_eq!(data["sold"], 10_000);
    assert_eq!(data["fee"], 50);
    assert_eq!(data["bought"], 9_215);
    assert_eq!(data["rate"], "0.9215");

    database.cleanup().await;
}

#[tokio::test]
async fn conversions_page_newest_first_and_scope_to_their_owner() {
    let Some(database) = TestSchema::new("fx-history").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = service(&database.pool);
    let owner = Uuid::new_v4();
    let usd = open_wallet(&service, owner, "USD").await;
    open_wallet(&service, owner, "EUR").await;
    service.deposit(usd, usd_money(100_000)).await.unwrap();

    let empty = service.conversions(owner, "", 20).await.unwrap();
    assert!(empty.conversions.is_empty());
    assert!(empty.next_cursor.is_empty());

    let mut created = Vec::new();
    for amount in [10_000, 20_000, 30_000] {
        let quote = service
            .quote(owner, price_quote("USD", "EUR", amount, 0))
            .await
            .unwrap();
        let used = service.convert(owner, quote.id).await.unwrap();
        created.push((used.id, used.transaction_id.unwrap()));
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    let other = Uuid::new_v4();
    let other_usd = open_wallet(&service, other, "USD").await;
    open_wallet(&service, other, "EUR").await;
    service.deposit(other_usd, usd_money(20_000)).await.unwrap();
    let other_quote = service
        .quote(other, price_quote("USD", "EUR", 5_000, 0))
        .await
        .unwrap();
    let other_used = service.convert(other, other_quote.id).await.unwrap();

    let first = service.conversions(owner, "", 2).await.unwrap();
    assert_eq!(first.conversions.len(), 2);
    assert!(!first.next_cursor.is_empty());
    let newest = &first.conversions[0];
    assert_eq!(newest.transaction_id, created[2].1);
    assert_eq!(newest.quote_id, created[2].0);
    assert_eq!(newest.sell_currency, "USD");
    assert_eq!(newest.sell_amount, 30_000);
    assert_eq!(newest.buy_currency, "EUR");
    assert_eq!(newest.buy_amount, 27_645);
    assert_eq!(newest.fee, 150);
    assert_eq!(newest.rate.to_string(), "0.9215");
    assert!(newest.created_at > first.conversions[1].created_at);
    assert_eq!(first.conversions[1].transaction_id, created[1].1);

    let second = service
        .conversions(owner, &first.next_cursor, 2)
        .await
        .unwrap();
    assert_eq!(second.conversions.len(), 1);
    assert!(second.next_cursor.is_empty());
    assert_eq!(second.conversions[0].transaction_id, created[0].1);
    assert_ne!(
        second.conversions[0].transaction_id,
        other_used.transaction_id.unwrap()
    );

    let other_page = service.conversions(other, "", 20).await.unwrap();
    assert_eq!(other_page.conversions.len(), 1);
    assert_eq!(
        other_page.conversions[0].transaction_id,
        other_used.transaction_id.unwrap()
    );
    assert_eq!(other_page.conversions[0].sell_amount, 5_000);

    let bad = service
        .conversions(owner, "not a cursor", 20)
        .await
        .unwrap_err();
    assert_eq!(bad.fields().unwrap()["cursor"], "invalid cursor");
    let bad = service.conversions(owner, "", 0).await.unwrap_err();
    assert_eq!(bad.fields().unwrap()["limit"], "must be between 1 and 100");
    let bad = service.conversions(owner, "", 101).await.unwrap_err();
    assert_eq!(bad.fields().unwrap()["limit"], "must be between 1 and 100");

    database.cleanup().await;
}

#[tokio::test]
async fn a_quote_prices_a_purchase_with_the_cost_rounded_up() {
    let Some(database) = TestSchema::new("fx-buy").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = service(&database.pool);
    let owner = Uuid::new_v4();
    let usd = open_wallet(&service, owner, "USD").await;
    let _ = open_wallet(&service, owner, "EUR").await;

    let quote = service
        .quote(owner, price_quote("USD", "EUR", 0, 5_000))
        .await
        .unwrap();
    assert_eq!(quote.sell_amount, 5_426);
    assert_eq!(quote.buy_amount, 5_000);
    assert_eq!(quote.fee, 28);
    assert_eq!(service.balance(usd).await.unwrap().balance, 0);

    database.cleanup().await;
}

#[tokio::test]
async fn quote_validation_matches_the_go_rules() {
    let Some(database) = TestSchema::new("fx-rules").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = service(&database.pool);
    let owner = Uuid::new_v4();

    let same = service
        .quote(owner, price_quote("USD", "USD", 100, 0))
        .await
        .unwrap_err();
    assert_eq!(same.fields().unwrap()["to"], "must be a different currency");

    let unsupported = service
        .quote(owner, price_quote("USD", "CHF", 100, 0))
        .await
        .unwrap_err();
    assert_eq!(unsupported.fields().unwrap()["to"], "unsupported currency");

    let neither = service
        .quote(owner, price_quote("USD", "EUR", 0, 0))
        .await
        .unwrap_err();
    assert_eq!(
        neither.fields().unwrap()["sell_amount"],
        "set either sell_amount or buy_amount"
    );

    let both = service
        .quote(owner, price_quote("USD", "EUR", 100, 100))
        .await
        .unwrap_err();
    assert_eq!(
        both.fields().unwrap()["sell_amount"],
        "set either sell_amount or buy_amount"
    );

    let negative = service
        .quote(owner, price_quote("USD", "EUR", -1, 0))
        .await
        .unwrap_err();
    assert!(negative.fields().unwrap().contains_key("sell_amount"));

    let too_large = service
        .quote(owner, price_quote("USD", "EUR", 100_000_001, 0))
        .await
        .unwrap_err();
    assert!(too_large.fields().unwrap().contains_key("sell_amount"));

    let tiny = service
        .quote(owner, price_quote("JPY", "USD", 1, 0))
        .await
        .unwrap_err();
    assert_eq!(
        tiny.fields().unwrap()["sell_amount"],
        "too small to buy anything"
    );

    database.cleanup().await;
}

#[tokio::test]
async fn conversion_needs_both_wallets_and_the_fee() {
    let Some(database) = TestSchema::new("fx-wallets").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = service(&database.pool);
    let owner = Uuid::new_v4();
    let usd = open_wallet(&service, owner, "USD").await;

    let quote = service
        .quote(owner, price_quote("USD", "EUR", 10_000, 0))
        .await
        .unwrap();
    let missing = service.convert(owner, quote.id).await.unwrap_err();
    assert_eq!(missing.code(), ErrorCode::WalletRequired.code());

    let _ = open_wallet(&service, owner, "EUR").await;
    let quote = service
        .quote(owner, price_quote("USD", "EUR", 10_000, 0))
        .await
        .unwrap();
    let poor = service.convert(owner, quote.id).await.unwrap_err();
    assert_eq!(poor.code(), ErrorCode::InsufficientFunds.code());

    service.deposit(usd, usd_money(10_049)).await.unwrap();
    let still_poor = service.convert(owner, quote.id).await.unwrap_err();
    assert_eq!(still_poor.code(), ErrorCode::InsufficientFunds.code());

    service.deposit(usd, usd_money(1)).await.unwrap();
    service.convert(owner, quote.id).await.unwrap();

    database.cleanup().await;
}

#[tokio::test]
async fn an_expired_quote_is_refused() {
    let Some(database) = TestSchema::new("fx-expired").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = service(&database.pool);
    let owner = Uuid::new_v4();
    let usd = open_wallet(&service, owner, "USD").await;
    let _ = open_wallet(&service, owner, "EUR").await;
    service.deposit(usd, usd_money(20_000)).await.unwrap();

    let quote = service
        .quote(owner, price_quote("USD", "EUR", 10_000, 0))
        .await
        .unwrap();
    sqlx::query("UPDATE fx_quotes SET expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(quote.id)
        .execute(&database.pool)
        .await
        .unwrap();

    let expired = service.convert(owner, quote.id).await.unwrap_err();
    assert_eq!(expired.code(), ErrorCode::QuoteExpired.code());

    database.cleanup().await;
}

// ---------- reports ----------

#[tokio::test]
async fn statements_page_in_order_with_a_running_balance() {
    let Some(database) = TestSchema::new("statement").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let owner = Uuid::new_v4();
    let wallet = open_wallet(&service, owner, "USD").await;
    let settlement = service
        .store()
        .system_account(SETTLEMENT_ACCOUNT, "USD")
        .await
        .unwrap();

    sqlx::query(
        r#"
        WITH txs AS (
            INSERT INTO transactions (description)
            SELECT 'deposit' FROM generate_series(1, 1001) RETURNING id)
        INSERT INTO entries (transaction_id, account_id, direction, amount, currency)
        SELECT id, account, direction::entry_direction, 1, 'USD'
        FROM txs, (VALUES ($1::uuid, 'credit'), ($2::uuid, 'debit')) AS e (account, direction)
        "#,
    )
    .bind(wallet)
    .bind(settlement.id)
    .execute(&database.pool)
    .await
    .unwrap();

    let day = Utc::now().date_naive();
    let midnight = Utc.from_utc_datetime(&day.and_hms_opt(0, 0, 0).unwrap());
    let lines = service.statement(wallet, midnight, midnight).await.unwrap();
    assert_eq!(lines.len(), 1001);
    for (index, line) in lines.iter().enumerate() {
        assert_eq!(line.balance, index as i64 + 1);
        assert_eq!(line.amount, 1);
    }

    database.cleanup().await;
}

#[tokio::test]
async fn the_trial_balance_balances_each_currency() {
    let Some(database) = TestSchema::new("trial").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let owner = Uuid::new_v4();
    let usd = open_wallet(&service, owner, "USD").await;
    service.deposit(usd, usd_money(5_000)).await.unwrap();

    let rows = service
        .trial_balance(Utc::now() + ChronoDuration::seconds(5))
        .await
        .unwrap();
    let totals: Vec<_> = rows.iter().filter(|row| row.account == "total").collect();
    assert!(!totals.is_empty());
    for total in totals {
        assert_eq!(total.debits, total.credits, "{}", total.currency);
    }
    let wallets = rows
        .iter()
        .find(|row| row.account == "customer wallets")
        .unwrap();
    assert_eq!(wallets.credits, 5_000);

    database.cleanup().await;
}

#[tokio::test]
async fn reconcile_finds_a_hand_edited_ledger() {
    let Some(database) = TestSchema::new("reconcile").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let service = plain_service(&database.pool);
    let owner = Uuid::new_v4();
    let wallet = open_wallet(&service, owner, "USD").await;
    let posted: PostedTransaction = service.deposit(wallet, usd_money(5_000)).await.unwrap();

    let before = service.reconcile().await.unwrap();
    assert_eq!(before.checks, 5);
    assert!(before.discrepancies.is_empty(), "{before:?}");

    let mut transaction = database.pool.begin().await.unwrap();
    let replica = sqlx::query("SET LOCAL session_replication_role = replica")
        .execute(&mut *transaction)
        .await;
    if replica.is_err() {
        eprintln!("skipping tampering: this role cannot disable triggers");
        database.cleanup().await;
        return;
    }
    sqlx::query(
        "UPDATE entries SET amount = amount + 1000
         WHERE transaction_id = $1 AND direction = 'credit'",
    )
    .bind(posted.transaction.id)
    .execute(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();

    let after = service.reconcile().await.unwrap();
    let found: Vec<_> = after
        .discrepancies
        .iter()
        .map(|d| {
            format!(
                "{} {} {} {} {}",
                d.check, d.reference, d.currency, d.expected, d.actual
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            "trial_balance all entries USD 0 -1000".to_owned(),
            format!(
                "unbalanced_transaction {} USD 0 -1000",
                posted.transaction.id
            ),
        ]
    );

    database.cleanup().await;
}

#[tokio::test]
async fn wallet_queries_cover_ledger_holds_fx_and_reports() {
    let Some(db) = TestSchema::new("wallet").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let settlement = wallet::dao::get_system_account(
        &db.pool,
        GetSystemAccountParams {
            name: "settlement".to_owned(),
            currency: "USD".to_owned(),
        },
    )
    .await
    .expect("find settlement account")
    .expect("migrations seeded settlement USD");
    assert_eq!(settlement.kind, AccountKind::System);
    assert_eq!(settlement.normal_balance, EntryDirection::Debit);
    assert!(settlement.owner_id.is_none());

    let owner_id = Uuid::new_v4();
    let account = wallet::dao::create_account(
        &db.pool,
        CreateAccountParams {
            kind: AccountKind::Wallet,
            owner_id: Some(owner_id),
            name: "main".to_owned(),
            currency: "USD".to_owned(),
            normal_balance: EntryDirection::Debit,
        },
    )
    .await
    .expect("create wallet account");
    assert_eq!(account.kind, AccountKind::Wallet);
    assert_eq!(account.owner_id, Some(owner_id));
    assert!(!account.frozen);
    assert_eq!(
        wallet::dao::get_account(&db.pool, account.id)
            .await
            .expect("get account")
            .expect("account exists")
            .id,
        account.id
    );
    assert_eq!(
        wallet::dao::list_accounts_by_owner(&db.pool, owner_id)
            .await
            .expect("list owner accounts")
            .len(),
        1
    );
    assert_eq!(
        wallet::dao::get_wallet_by_currency(
            &db.pool,
            GetWalletByCurrencyParams {
                owner_id: Some(owner_id),
                currency: "USD".to_owned(),
            },
        )
        .await
        .expect("find wallet by currency")
        .expect("wallet exists")
        .id,
        account.id
    );
    assert_eq!(
        wallet::dao::lock_account(&db.pool, account.id)
            .await
            .expect("lock account"),
        Some(account.id)
    );

    let mut transaction = db.pool.begin().await.expect("begin ledger transaction");
    let journal = wallet::dao::create_transaction(&mut *transaction, "deposit")
        .await
        .expect("create journal transaction");
    let debit = wallet::dao::create_entry(
        &mut *transaction,
        CreateEntryParams {
            transaction_id: journal.id,
            account_id: account.id,
            direction: EntryDirection::Debit,
            amount: 100,
            currency: "USD".to_owned(),
        },
    )
    .await
    .expect("debit wallet");
    wallet::dao::create_entry(
        &mut *transaction,
        CreateEntryParams {
            transaction_id: journal.id,
            account_id: settlement.id,
            direction: EntryDirection::Credit,
            amount: 100,
            currency: "USD".to_owned(),
        },
    )
    .await
    .expect("credit settlement");
    transaction
        .commit()
        .await
        .expect("commit balanced transaction");
    assert_eq!(debit.amount, 100);

    let balance = wallet::dao::get_account_balance(&db.pool, account.id)
        .await
        .expect("read account balance")
        .expect("account balance exists");
    assert_eq!(balance.balance, 100);
    assert_eq!(
        wallet::dao::list_entries_by_account(
            &db.pool,
            ListEntriesByAccountParams {
                account_id: account.id,
                before_id: i64::MAX,
                page_size: 10,
            },
        )
        .await
        .expect("list entries")
        .len(),
        1
    );
    assert_eq!(
        wallet::dao::balance_before(
            &db.pool,
            BalanceBeforeParams {
                account_id: account.id,
                before: Utc::now() + ChronoDuration::seconds(5),
            },
        )
        .await
        .expect("balance before"),
        100
    );
    let statement = wallet::dao::statement_page(
        &db.pool,
        StatementPageParams {
            account_id: account.id,
            after_at: Utc::now() - ChronoDuration::hours(1),
            after_id: 0,
            until: Utc::now() + ChronoDuration::hours(1),
            page_size: 10,
        },
    )
    .await
    .expect("statement page");
    assert_eq!(statement.len(), 1);
    assert_eq!(statement[0].description, "deposit");
    assert_eq!(statement[0].direction, EntryDirection::Debit);

    let trial = wallet::dao::trial_balance(&db.pool, Utc::now() + ChronoDuration::hours(1))
        .await
        .expect("trial balance");
    let total = trial
        .iter()
        .find(|row| row.currency == "USD" && row.account == "total")
        .expect("USD total row");
    assert_eq!(total.debits, total.credits);
    assert_eq!(total.debits, 100);

    let hold_id = Uuid::new_v4();
    let hold = wallet::dao::create_hold(
        &db.pool,
        CreateHoldParams {
            id: hold_id,
            wallet_id: account.id,
            amount: 25,
            currency: "USD".to_owned(),
            hold_tx_id: journal.id,
        },
    )
    .await
    .expect("create hold");
    assert_eq!(hold.status, HoldStatus::Held);
    assert_eq!(
        wallet::dao::lock_hold(&db.pool, hold_id)
            .await
            .expect("lock hold")
            .expect("hold exists")
            .id,
        hold_id
    );
    let settled = wallet::dao::settle_hold(
        &db.pool,
        SettleHoldParams {
            id: hold_id,
            status: HoldStatus::Captured,
            settled_to: Some(account.id),
            settle_tx_id: Some(journal.id),
        },
    )
    .await
    .expect("settle hold")
    .expect("hold was still held");
    assert_eq!(settled.status, HoldStatus::Captured);
    assert_eq!(settled.settle_tx_id, Some(journal.id));
    assert!(settled.settled_at.is_some());
    assert!(
        wallet::dao::settle_hold(
            &db.pool,
            SettleHoldParams {
                id: hold_id,
                status: HoldStatus::Released,
                settled_to: None,
                settle_tx_id: None,
            },
        )
        .await
        .expect("settle already settled hold")
        .is_none()
    );

    let quote_id = Uuid::new_v4();
    let quote = wallet::dao::create_quote(
        &db.pool,
        CreateQuoteParams {
            id: quote_id,
            owner_id,
            sell_currency: "USD".to_owned(),
            sell_amount: 1_000,
            buy_currency: "EUR".to_owned(),
            buy_amount: 900,
            fee: 10,
            rate: 9_000_000_000,
            ttl_seconds: 60.0,
        },
    )
    .await
    .expect("create quote");
    assert_eq!(quote.rate, 9_000_000_000);
    let locked = wallet::dao::lock_quote(
        &db.pool,
        LockQuoteParams {
            id: quote_id,
            owner_id,
        },
    )
    .await
    .expect("lock quote")
    .expect("quote exists");
    assert!(!locked.expired);
    assert!(locked.transaction_id.is_none());
    let used = wallet::dao::use_quote(
        &db.pool,
        UseQuoteParams {
            id: quote_id,
            transaction_id: Some(journal.id),
        },
    )
    .await
    .expect("use quote")
    .expect("quote exists");
    assert_eq!(used.transaction_id, Some(journal.id));

    let event_id = Uuid::new_v4();
    let payload = r#"{"b":1,"a":2}"#.to_owned();
    wallet::dao::insert_outbox_event(
        &db.pool,
        wallet::dao::InsertOutboxEventParams {
            event_id,
            subject: "wallet.events.credited".to_owned(),
            payload: payload.clone(),
            trace_context: json!({"traceparent": "00-wallet-01"}),
        },
    )
    .await
    .expect("insert wallet outbox event");
    let stored: (String, serde_json::Value) =
        sqlx::query_as("SELECT payload::text, trace_context FROM outbox WHERE event_id = $1")
            .bind(event_id)
            .fetch_one(&db.pool)
            .await
            .expect("read wallet outbox event");
    assert_eq!(stored.0, payload);
    assert_eq!(stored.1, json!({"traceparent": "00-wallet-01"}));
    db.cleanup().await;
}

// ---------- scheduled jobs ----------

#[test]
fn jobs_compute_their_next_utc_slot() {
    let job = Job {
        name: "reconcile".to_owned(),
        every: Duration::from_secs(24 * 60 * 60),
        at: Duration::from_secs(2 * 60 * 60),
        run: Arc::new(|| Box::pin(async { Ok(json!({})) })),
    };
    let before = Utc.with_ymd_and_hms(2026, 12, 17, 1, 0, 0).unwrap();
    let due = Utc.with_ymd_and_hms(2026, 12, 17, 2, 0, 0).unwrap();
    let after = Utc.with_ymd_and_hms(2026, 12, 17, 3, 0, 0).unwrap();
    let tomorrow = Utc.with_ymd_and_hms(2026, 12, 18, 2, 0, 0).unwrap();
    assert_eq!(job.next(before), due);
    assert_eq!(job.next(due), tomorrow);
    assert_eq!(job.next(after), tomorrow);

    let hourly = Job {
        every: Duration::from_secs(60 * 60),
        at: Duration::from_secs(30 * 60),
        ..job
    };
    let t = Utc.with_ymd_and_hms(2026, 12, 17, 3, 45, 0).unwrap();
    assert_eq!(
        hourly.next(t),
        Utc.with_ymd_and_hms(2026, 12, 17, 4, 30, 0).unwrap()
    );
}

#[tokio::test]
async fn runner_records_a_succeeded_job_run() {
    let Some(database) = TestSchema::new("runner").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let runs = Arc::new(AtomicUsize::new(0));
    let counter = runs.clone();
    let job = Job {
        name: "test-job".to_owned(),
        every: Duration::from_millis(80),
        at: Duration::ZERO,
        run: Arc::new(move || {
            let counter = counter.clone();
            Box::pin(async move {
                let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(json!({"runs": n}))
            })
        }),
    };
    let runner = Runner::new(database.pool.clone(), vec![job]);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        runner
            .run_until(async move {
                let _ = stop_rx.await;
            })
            .await;
    });

    let mut row: Option<(String, Value)> = None;
    for _ in 0..100 {
        row = sqlx::query_as(
            "SELECT status, summary FROM job_runs WHERE job = 'test-job' AND status = 'succeeded' ORDER BY id LIMIT 1",
        )
        .fetch_optional(&database.pool)
        .await
        .unwrap();
        if row.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, summary) = row.expect("the job ran");
    assert_eq!(status, "succeeded");
    assert!(summary["runs"].as_u64().unwrap() >= 1);
    let _ = stop_tx.send(());
    task.await.unwrap();
    database.cleanup().await;
}

#[tokio::test]
async fn elector_keeps_one_leader_and_hands_over() {
    let Some(dsn) = std::env::var("MICRO_PAYMENTS_TEST_DATABASE_URL").ok() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let lock = format!("test-jobs-{}", Uuid::new_v4());
    let started = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));

    let lead = |started: Arc<AtomicUsize>,
                active: Arc<AtomicUsize>,
                max_active: Arc<AtomicUsize>| {
        move |mut stop: watch::Receiver<bool>| {
            let started = started.clone();
            let active = active.clone();
            let max_active = max_active.clone();
            Box::pin(async move {
                started.fetch_add(1, Ordering::SeqCst);
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now, Ordering::SeqCst);
                while !*stop.borrow() {
                    if stop.changed().await.is_err() {
                        break;
                    }
                }
                active.fetch_sub(1, Ordering::SeqCst);
            }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        }
    };

    let first = Elector::new(&dsn, &lock);
    let second = Elector::new(&dsn, &lock);
    let (tx1, rx1) = watch::channel(false);
    let (tx2, rx2) = watch::channel(false);
    let task1 = tokio::spawn({
        let lead = lead(started.clone(), active.clone(), max_active.clone());
        async move { first.run_until(lead, rx1).await }
    });

    let wait_started = |target: usize| {
        let started = started.clone();
        async move {
            for _ in 0..200 {
                if started.load(Ordering::SeqCst) >= target {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("leader did not start {target} times");
        }
    };
    wait_started(1).await;
    // Start the second replica only after the first leads, so the handover
    // direction is deterministic: first -> second.
    let task2 = tokio::spawn({
        let lead = lead(started.clone(), active.clone(), max_active.clone());
        async move { second.run_until(lead, rx2).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(started.load(Ordering::SeqCst), 1);
    assert_eq!(active.load(Ordering::SeqCst), 1);

    let _ = tx1.send(true);
    task1.await.unwrap();
    wait_started(2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(active.load(Ordering::SeqCst), 1);
    assert_eq!(max_active.load(Ordering::SeqCst), 1);

    let _ = tx2.send(true);
    task2.await.unwrap();
    assert_eq!(active.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn elector_recampaigns_when_its_leader_exits() {
    let Some(dsn) = std::env::var("MICRO_PAYMENTS_TEST_DATABASE_URL").ok() else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    let lock = format!("test-jobs-lead-exit-{}", Uuid::new_v4());
    let starts = Arc::new(AtomicUsize::new(0));
    let counter = starts.clone();
    let lead = move |_stop: watch::Receiver<bool>| {
        let counter = counter.clone();
        Box::pin(async move {
            counter.fetch_add(1, Ordering::SeqCst);
        }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
    };

    let mut elector = Elector::new(&dsn, &lock);
    elector.retry = Duration::from_millis(10);
    let (tx, rx) = watch::channel(false);
    let task = tokio::spawn(async move { elector.run_until(lead, rx).await });

    for _ in 0..200 {
        if starts.load(Ordering::SeqCst) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        starts.load(Ordering::SeqCst) >= 2,
        "the elector kept a dead leader instead of campaigning again"
    );

    let _ = tx.send(true);
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("elector did not stop")
        .unwrap();
}
