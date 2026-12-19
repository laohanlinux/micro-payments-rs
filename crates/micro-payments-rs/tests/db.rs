//! PostgreSQL integration coverage for the ported payments database layer.
//!
//! Set `MICRO_PAYMENTS_TEST_DATABASE_URL` to a disposable PostgreSQL database
//! owned by a superuser to run these tests. Without it, they skip cleanly.

use std::{
    str::FromStr as _,
    time::{SystemTime, UNIX_EPOCH},
};

use micro_payments_rs::db::{
    MigrateError, Service, migrations,
    notification::{self, InsertDeadLetterParams, InsertNotificationParams, MarkReplayedParams},
};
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
