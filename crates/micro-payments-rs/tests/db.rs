//! PostgreSQL integration coverage for the ported payments database layer.
//!
//! Set `MICRO_PAYMENTS_TEST_DATABASE_URL` to a disposable PostgreSQL database
//! owned by a superuser to run these tests. Without it, they skip cleanly.

use std::{
    str::FromStr as _,
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::{Duration, Utc};
use micro_payments_rs::db::{
    MigrateError, Service,
    auth::{self, CreateRefreshTokenParams, CreateUserParams},
    migrations,
    notification::{self, InsertDeadLetterParams, InsertNotificationParams, MarkReplayedParams},
    transfer::{
        self, AdvanceTransferParams, ClaimTransfersParams, CreateTransferParams,
        GetTransferByKeyParams, InsertDecisionParams, InsertOutboxEventParams, InsertStepParams,
        PaidBeforeParams, RetryTransferParams,
    },
    wallet::{
        self, AccountKind, BalanceBeforeParams, CreateAccountParams, CreateEntryParams,
        CreateHoldParams, CreateQuoteParams, EntryDirection, GetSystemAccountParams,
        GetWalletByCurrencyParams, HoldStatus, ListEntriesByAccountParams, LockQuoteParams,
        SettleHoldParams, StatementPageParams, UseQuoteParams,
    },
    webhook::{
        self, CreateEndpointParams, DeleteEndpointParams, FanOutParams, ListDeliveriesParams,
        RecordAttemptParams, ReplayParams,
    },
};
use serde_json::json;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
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
        ensure_shared_objects(&admin).await;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        let name = format!(
            "micro_payments_rs_{prefix}_{}_{}",
            std::process::id(),
            nanos
        );
        let create = format!(r#"CREATE SCHEMA "{name}""#);
        sqlx::query(&create)
            .execute(&admin)
            .await
            .unwrap_or_else(|error| panic!("create schema {name}: {error}"));

        let search_path = format!("{name},public");
        let options = PgConnectOptions::from_str(&url)
            .expect("the test database URL parses")
            .options([("search_path", search_path)]);
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .unwrap_or_else(|error| panic!("connect with schema {name}: {error}"));
        Some(Self { pool, admin, name })
    }

    async fn apply(&self, service: Service) {
        let expected = service
            .migrations()
            .last()
            .map_or(0, |migration| migration.version);
        assert_eq!(
            migrations::run(&self.pool, service.migrations())
                .await
                .unwrap_or_else(|error| panic!("migrate {}: {error}", service.as_str())),
            expected
        );
        assert_eq!(
            migrations::run(&self.pool, service.migrations())
                .await
                .expect("an idempotent migrate"),
            expected
        );
    }

    async fn cleanup(self) {
        self.pool.close().await;
        let drop = format!(r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#, self.name);
        let _ = sqlx::query(&drop).execute(&self.admin).await;
        self.admin.close().await;
    }
}

async fn ensure_shared_objects(admin: &PgPool) {
    let mut connection = admin.acquire().await.expect("acquire an admin connection");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(ADMIN_SETUP_LOCK)
        .execute(&mut *connection)
        .await
        .expect("lock shared setup");

    let setup = async {
        sqlx::query("CREATE EXTENSION IF NOT EXISTS citext SCHEMA public")
            .execute(&mut *connection)
            .await?;
        sqlx::raw_sql(
            r#"
            DO $$
            BEGIN
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'auth_app') THEN
                    CREATE ROLE auth_app;
                END IF;
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'wallet_app') THEN
                    CREATE ROLE wallet_app;
                END IF;
                IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'transfer_app') THEN
                    CREATE ROLE transfer_app;
                END IF;
            END
            $$;
            "#,
        )
        .execute(&mut *connection)
        .await?;
        Ok::<(), sqlx::Error>(())
    }
    .await;

    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(ADMIN_SETUP_LOCK)
        .execute(&mut *connection)
        .await;
    setup.expect("install citext and application roles");
}

#[tokio::test]
async fn migration_runner_tracks_versions_dirty_state_and_rollbacks() {
    let Some(db) = TestSchema::new("migrations").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };

    assert_eq!(
        migrations::run(&db.pool, migrations::NOTIFICATION)
            .await
            .expect("apply notification migrations"),
        2
    );
    let rows: Vec<(i64, bool)> = sqlx::query_as("SELECT version, dirty FROM schema_migrations")
        .fetch_all(&db.pool)
        .await
        .expect("read schema_migrations");
    assert_eq!(rows, [(2, false)]);

    sqlx::query("UPDATE schema_migrations SET dirty = true")
        .execute(&db.pool)
        .await
        .expect("mark dirty");
    let error = migrations::run(&db.pool, migrations::NOTIFICATION)
        .await
        .expect_err("a dirty database must refuse to migrate");
    assert!(matches!(error, MigrateError::Dirty(2)), "{error}");
    sqlx::query("UPDATE schema_migrations SET dirty = false")
        .execute(&db.pool)
        .await
        .expect("clear dirty");

    assert_eq!(
        migrations::rollback_one(&db.pool, migrations::NOTIFICATION)
            .await
            .expect("roll back notification version 2"),
        1
    );
    let columns: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = 'notifications' AND column_name = 'locked_at'",
    )
    .fetch_one(&db.pool)
    .await
    .expect("inspect columns");
    assert_eq!(columns, 0);

    assert_eq!(
        migrations::rollback_one(&db.pool, migrations::NOTIFICATION)
            .await
            .expect("roll back notification version 1"),
        0
    );
    let tables: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.tables \
         WHERE table_schema = current_schema() AND table_name = 'notifications'",
    )
    .fetch_one(&db.pool)
    .await
    .expect("inspect tables");
    assert_eq!(tables, 0);

    let error = migrations::rollback_one(&db.pool, migrations::NOTIFICATION)
        .await
        .expect_err("nothing is left to roll back");
    assert!(
        matches!(error, MigrateError::NoAppliedMigrations),
        "{error}"
    );
    assert_eq!(
        migrations::migrations("notification").map(<[_]>::len),
        Some(2)
    );
    assert!(migrations::migrations("unknown").is_none());

    db.cleanup().await;
}

#[tokio::test]
async fn auth_queries_cover_users_and_refresh_tokens() {
    let Some(db) = TestSchema::new("auth").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    db.apply(Service::Auth).await;

    let user = auth::create_user(
        &db.pool,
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
        auth::get_user(&db.pool, user.id)
            .await
            .expect("get user")
            .expect("the user exists")
            .id,
        user.id
    );
    assert_eq!(
        auth::get_user_by_email(&db.pool, "alice@example.com")
            .await
            .expect("case-insensitive email lookup")
            .expect("the user exists")
            .id,
        user.id
    );
    assert!(
        auth::get_user(&db.pool, Uuid::new_v4())
            .await
            .expect("missing user")
            .is_none()
    );

    let family_id = Uuid::new_v4();
    let first_hash = vec![1_u8; 32];
    let expires_at = Utc::now() + Duration::hours(1);
    auth::create_refresh_token(
        &db.pool,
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
    let first = auth::get_refresh_token_for_update(&db.pool, &first_hash)
        .await
        .expect("lock first token")
        .expect("first token exists");
    assert!(first.rotated_at.is_none());

    let second_hash = vec![2_u8; 32];
    auth::create_refresh_token(
        &db.pool,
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
    auth::rotate_refresh_token(&db.pool, first.id)
        .await
        .expect("rotate token");
    assert!(
        auth::get_refresh_token_for_update(&db.pool, &first_hash)
            .await
            .expect("read rotated token")
            .expect("token exists")
            .rotated_at
            .is_some()
    );
    assert_eq!(
        auth::revoke_family_of(&db.pool, &second_hash)
            .await
            .expect("revoke family by token"),
        2
    );
    assert_eq!(
        auth::revoke_family(&db.pool, family_id)
            .await
            .expect("revoke already revoked family"),
        0
    );

    let queries = auth::Queries::new(db.pool.clone());
    assert_eq!(
        queries
            .get_user(user.id)
            .await
            .expect("pool-backed query")
            .expect("the user exists")
            .id,
        user.id
    );
    db.cleanup().await;
}

#[tokio::test]
async fn notification_queries_are_idempotent_and_replay_dead_letters() {
    let Some(db) = TestSchema::new("notification").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    db.apply(Service::Notification).await;

    let params = InsertNotificationParams {
        event_id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        recipient: "alice@example.com".to_owned(),
        subject: "Transfer completed".to_owned(),
    };
    assert_eq!(
        notification::insert_notification(&db.pool, params.clone())
            .await
            .expect("insert notification"),
        1
    );
    assert_eq!(
        notification::insert_notification(&db.pool, params)
            .await
            .expect("duplicate notification"),
        0
    );

    let letter = InsertDeadLetterParams {
        stream: "ORDERS".to_owned(),
        seq: 7,
        subject: "orders.7".to_owned(),
        payload: vec![0, 1, 255],
        error: "boom".to_owned(),
        deliveries: 3,
    };
    notification::insert_dead_letter(&db.pool, letter.clone())
        .await
        .expect("insert dead letter");
    notification::insert_dead_letter(&db.pool, letter)
        .await
        .expect("duplicate dead letter is ignored");

    let letters = notification::list_dead_letters(&db.pool)
        .await
        .expect("list dead letters");
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0].stream, "ORDERS");
    assert_eq!(letters[0].seq, 7);
    assert_eq!(letters[0].payload, vec![0, 1, 255]);
    assert_eq!(letters[0].deliveries, 3);
    assert!(letters[0].replayed_at.is_none());

    notification::mark_replayed(
        &db.pool,
        MarkReplayedParams {
            stream: "ORDERS".to_owned(),
            seq: 7,
        },
    )
    .await
    .expect("mark replayed");
    assert!(
        notification::list_dead_letters(&db.pool)
            .await
            .expect("list pending dead letters")
            .is_empty()
    );
    db.cleanup().await;
}

#[tokio::test]
async fn transfer_queries_cover_saga_progression_and_outbox() {
    let Some(db) = TestSchema::new("transfer").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    db.apply(Service::Transfer).await;

    let user_id = Uuid::new_v4();
    let from_wallet_id = Uuid::new_v4();
    let to_wallet_id = Uuid::new_v4();
    let trace = json!({"traceparent": "00-abc-01"});
    let created = transfer::create_transfer(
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
        transfer::create_transfer(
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
        transfer::get_transfer(&db.pool, created.id)
            .await
            .expect("get transfer")
            .expect("transfer exists")
            .id,
        created.id
    );
    assert_eq!(
        transfer::get_transfer_by_key(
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

    let claimed = transfer::claim_transfers(
        &db.pool,
        ClaimTransfersParams {
            lease_until: Utc::now() + Duration::seconds(30),
            batch_size: 10,
        },
    )
    .await
    .expect("claim transfers");
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, created.id);
    assert_eq!(claimed[0].version, 2);

    let advanced = transfer::advance_transfer(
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
        transfer::retry_transfer(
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
    let retried = transfer::get_transfer(&db.pool, created.id)
        .await
        .expect("get retried transfer")
        .expect("transfer exists");
    assert_eq!(retried.attempts, 1);
    assert_eq!(retried.version, 4);

    let completed = transfer::advance_transfer(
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
        transfer::advance_transfer(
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
        transfer::paid_before(
            &db.pool,
            PaidBeforeParams {
                user_id,
                to_wallet_id,
            },
        )
        .await
        .expect("paid before")
    );

    transfer::insert_step(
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
    transfer::insert_decision(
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
    transfer::insert_outbox_event(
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

#[tokio::test]
async fn wallet_queries_cover_ledger_holds_fx_and_reports() {
    let Some(db) = TestSchema::new("wallet").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    db.apply(Service::Wallet).await;

    let settlement = wallet::get_system_account(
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
    let account = wallet::create_account(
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
        wallet::get_account(&db.pool, account.id)
            .await
            .expect("get account")
            .expect("account exists")
            .id,
        account.id
    );
    assert_eq!(
        wallet::list_accounts_by_owner(&db.pool, owner_id)
            .await
            .expect("list owner accounts")
            .len(),
        1
    );
    assert_eq!(
        wallet::get_wallet_by_currency(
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
        wallet::lock_account(&db.pool, account.id)
            .await
            .expect("lock account"),
        Some(account.id)
    );

    let mut transaction = db.pool.begin().await.expect("begin ledger transaction");
    let journal = wallet::create_transaction(&mut *transaction, "deposit")
        .await
        .expect("create journal transaction");
    let debit = wallet::create_entry(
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
    wallet::create_entry(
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

    let balance = wallet::get_account_balance(&db.pool, account.id)
        .await
        .expect("read account balance")
        .expect("account balance exists");
    assert_eq!(balance.balance, 100);
    assert_eq!(
        wallet::list_entries_by_account(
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
        wallet::balance_before(
            &db.pool,
            BalanceBeforeParams {
                account_id: account.id,
                before: Utc::now() + Duration::seconds(5),
            },
        )
        .await
        .expect("balance before"),
        100
    );
    let statement = wallet::statement_page(
        &db.pool,
        StatementPageParams {
            account_id: account.id,
            after_at: Utc::now() - Duration::hours(1),
            after_id: 0,
            until: Utc::now() + Duration::hours(1),
            page_size: 10,
        },
    )
    .await
    .expect("statement page");
    assert_eq!(statement.len(), 1);
    assert_eq!(statement[0].description, "deposit");
    assert_eq!(statement[0].direction, EntryDirection::Debit);

    let trial = wallet::trial_balance(&db.pool, Utc::now() + Duration::hours(1))
        .await
        .expect("trial balance");
    let total = trial
        .iter()
        .find(|row| row.currency == "USD" && row.account == "total")
        .expect("USD total row");
    assert_eq!(total.debits, total.credits);
    assert_eq!(total.debits, 100);

    let hold_id = Uuid::new_v4();
    let hold = wallet::create_hold(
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
        wallet::lock_hold(&db.pool, hold_id)
            .await
            .expect("lock hold")
            .expect("hold exists")
            .id,
        hold_id
    );
    let settled = wallet::settle_hold(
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
        wallet::settle_hold(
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
    let quote = wallet::create_quote(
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
    let locked = wallet::lock_quote(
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
    let used = wallet::use_quote(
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
    wallet::insert_outbox_event(
        &db.pool,
        wallet::InsertOutboxEventParams {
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

#[tokio::test]
async fn webhook_queries_cover_fan_out_claims_attempts_and_replay() {
    let Some(db) = TestSchema::new("webhook").await else {
        eprintln!("skipping: MICRO_PAYMENTS_TEST_DATABASE_URL is not set");
        return;
    };
    db.apply(Service::Webhook).await;

    let user_id = Uuid::new_v4();
    let endpoint_id = Uuid::new_v4();
    let endpoint = webhook::create_endpoint(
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
    let endpoints = webhook::list_endpoints(&db.pool, user_id)
        .await
        .expect("list endpoints");
    assert_eq!(endpoints.len(), 1);
    assert_eq!(endpoints[0].id, endpoint_id);

    let event_id = Uuid::new_v4();
    let payload = br#"{"amount":500}"#.to_vec();
    assert_eq!(
        webhook::fan_out(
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
        webhook::fan_out(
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

    let claimed = webhook::claim_due(&db.pool, 10).await.expect("claim due");
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].event_id, event_id);
    assert_eq!(claimed[0].url, "https://example.com/hooks");
    assert_eq!(claimed[0].secret, "whsec_test");
    assert!(
        webhook::claim_due(&db.pool, 10)
            .await
            .expect("lease held")
            .is_empty()
    );

    webhook::record_attempt(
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
    let deliveries = webhook::list_deliveries(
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
        webhook::replay(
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
        webhook::claim_due(&db.pool, 10)
            .await
            .expect("replayed delivery is due")
            .len(),
        1
    );

    assert_eq!(
        webhook::delete_endpoint(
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
        webhook::delete_endpoint(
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
        webhook::list_deliveries(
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
