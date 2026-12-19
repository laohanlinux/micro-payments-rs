//! Every service's migrations compiled into the binary, plus a runner that
//! keeps golang-migrate's `schema_migrations` table and locking behavior.

use std::{fmt, time::Duration};

use sqlx::{Acquire as _, PgConnection, PgPool};

const ADVISORY_LOCK_KEY: i64 = 0x006d_6967_7261_7465;
const LOCK_RETRY: Duration = Duration::from_millis(50);

/// One numbered migration pair from `db/<service>/migrations`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub up: &'static str,
    pub down: &'static str,
}

/// A service whose database migrations are embedded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Auth,
    Notification,
    Transfer,
    Wallet,
    Webhook,
}

impl Service {
    pub const ALL: [Self; 5] = [
        Self::Auth,
        Self::Notification,
        Self::Transfer,
        Self::Wallet,
        Self::Webhook,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::Notification => "notification",
            Self::Transfer => "transfer",
            Self::Wallet => "wallet",
            Self::Webhook => "webhook",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|service| service.as_str() == value)
    }

    pub const fn migrations(self) -> &'static [Migration] {
        match self {
            Self::Auth => AUTH,
            Self::Notification => NOTIFICATION,
            Self::Transfer => TRANSFER,
            Self::Wallet => WALLET,
            Self::Webhook => WEBHOOK,
        }
    }
}

/// Errors from applying or rolling back migrations.
#[derive(Debug)]
pub enum MigrateError {
    Database(sqlx::Error),
    Dirty(i64),
    InvalidVersion(i64),
    NoAppliedMigrations,
    UnknownMigration(i64),
    UnknownService(String),
    Migration { version: i64, source: sqlx::Error },
}

impl fmt::Display for MigrateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "database error: {error}"),
            Self::Dirty(version) => write!(
                formatter,
                "migration {version} is dirty: fix the schema, then clear the dirty flag"
            ),
            Self::InvalidVersion(version) => {
                write!(formatter, "invalid migration version {version}")
            }
            Self::NoAppliedMigrations => write!(formatter, "no applied migrations to roll back"),
            Self::UnknownMigration(version) => {
                write!(formatter, "unknown migration version {version}")
            }
            Self::UnknownService(service) => {
                write!(formatter, "unknown database service {service:?}")
            }
            Self::Migration { version, source } => {
                write!(formatter, "migration {version} failed: {source}")
            }
        }
    }
}

impl std::error::Error for MigrateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Migration { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for MigrateError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

/// Returns one service's migrations, equivalent to Go's `db.Migrations`.
pub fn migrations(service: &str) -> Option<&'static [Migration]> {
    Service::parse(service).map(Service::migrations)
}

/// Applies every migration newer than the recorded version and returns the
/// version now in place. Safe to run repeatedly and concurrently.
pub async fn run(pool: &PgPool, migrations: &[Migration]) -> Result<i64, MigrateError> {
    let mut connection = pool.acquire().await?;
    lock(&mut connection).await?;
    let result = run_locked(&mut connection, migrations).await;
    if result.is_err() {
        let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
    }
    let unlock = unlock(&mut connection).await;
    finish(result, unlock)
}

/// Applies the migrations for a named service.
pub async fn run_service(pool: &PgPool, service: &str) -> Result<i64, MigrateError> {
    let set =
        migrations(service).ok_or_else(|| MigrateError::UnknownService(service.to_owned()))?;
    run(pool, set).await
}

/// Rolls back the most recently applied migration and returns the version
/// now in place, or `0` when no migration remains.
pub async fn rollback_one(pool: &PgPool, migrations: &[Migration]) -> Result<i64, MigrateError> {
    let mut connection = pool.acquire().await?;
    lock(&mut connection).await?;
    let result = rollback_locked(&mut connection, migrations).await;
    if result.is_err() {
        let _ = sqlx::query("ROLLBACK").execute(&mut *connection).await;
    }
    let unlock = unlock(&mut connection).await;
    finish(result, unlock)
}

async fn run_locked(
    connection: &mut PgConnection,
    migrations: &[Migration],
) -> Result<i64, MigrateError> {
    ensure_schema_table(connection).await?;

    let current: Option<(i64, bool)> = sqlx::query_as(
        "SELECT version, dirty FROM schema_migrations ORDER BY version DESC LIMIT 1",
    )
    .fetch_optional(&mut *connection)
    .await?;
    let (mut version, dirty) = current.unwrap_or((0, false));
    if dirty {
        return Err(MigrateError::Dirty(version));
    }

    let mut ordered: Vec<&Migration> = migrations.iter().collect();
    ordered.sort_by_key(|migration| migration.version);
    validate(&ordered)?;

    let pending: Vec<&Migration> = ordered
        .into_iter()
        .filter(|migration| migration.version > version)
        .collect();
    for migration in pending {
        set_version(connection, migration.version, true).await?;
        if let Err(source) = sqlx::raw_sql(migration.up).execute(&mut *connection).await {
            return Err(MigrateError::Migration {
                version: migration.version,
                source,
            });
        }
        set_version(connection, migration.version, false).await?;
        version = migration.version;
    }

    Ok(version)
}

async fn rollback_locked(
    connection: &mut PgConnection,
    migrations: &[Migration],
) -> Result<i64, MigrateError> {
    ensure_schema_table(connection).await?;

    let current: Option<(i64, bool)> = sqlx::query_as(
        "SELECT version, dirty FROM schema_migrations ORDER BY version DESC LIMIT 1",
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some((version, dirty)) = current else {
        return Err(MigrateError::NoAppliedMigrations);
    };
    if dirty {
        return Err(MigrateError::Dirty(version));
    }

    let mut ordered: Vec<&Migration> = migrations.iter().collect();
    ordered.sort_by_key(|migration| migration.version);
    validate(&ordered)?;

    let migration = ordered
        .iter()
        .copied()
        .find(|migration| migration.version == version)
        .ok_or(MigrateError::UnknownMigration(version))?;

    set_version(connection, migration.version, true).await?;
    if let Err(source) = sqlx::raw_sql(migration.down)
        .execute(&mut *connection)
        .await
    {
        return Err(MigrateError::Migration {
            version: migration.version,
            source,
        });
    }

    if let Some(previous) = ordered
        .iter()
        .copied()
        .filter(|candidate| candidate.version < migration.version)
        .max_by_key(|candidate| candidate.version)
    {
        set_version(connection, previous.version, false).await?;
        Ok(previous.version)
    } else {
        sqlx::query("DELETE FROM schema_migrations")
            .execute(&mut *connection)
            .await?;
        Ok(0)
    }
}

fn validate(ordered: &[&Migration]) -> Result<(), MigrateError> {
    let mut previous = None;
    for migration in ordered {
        if migration.version <= 0 {
            return Err(MigrateError::InvalidVersion(migration.version));
        }
        if previous == Some(migration.version) {
            return Err(MigrateError::InvalidVersion(migration.version));
        }
        previous = Some(migration.version);
    }
    Ok(())
}

async fn ensure_schema_table(connection: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS schema_migrations (\
             version bigint NOT NULL PRIMARY KEY, \
             dirty boolean NOT NULL\
         )",
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

async fn set_version(connection: &mut PgConnection, version: i64, dirty: bool) -> sqlx::Result<()> {
    let mut transaction = connection.begin().await?;
    sqlx::query("DELETE FROM schema_migrations")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("INSERT INTO schema_migrations (version, dirty) VALUES ($1, $2)")
        .bind(version)
        .bind(dirty)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await
}

async fn lock(connection: &mut PgConnection) -> sqlx::Result<()> {
    loop {
        let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
            .bind(ADVISORY_LOCK_KEY)
            .fetch_one(&mut *connection)
            .await?;
        if acquired {
            return Ok(());
        }
        tokio::time::sleep(LOCK_RETRY).await;
    }
}

async fn unlock(connection: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(ADVISORY_LOCK_KEY)
        .execute(&mut *connection)
        .await?;
    Ok(())
}

fn finish<T>(result: Result<T, MigrateError>, unlock: sqlx::Result<()>) -> Result<T, MigrateError> {
    match (result, unlock) {
        (Err(error), _) => Err(error),
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(error)) => Err(MigrateError::Database(error)),
    }
}

pub const AUTH: &[Migration] = &[
    Migration {
        version: 1,
        name: "users",
        up: include_str!("../../db/auth/migrations/000001_users.up.sql"),
        down: include_str!("../../db/auth/migrations/000001_users.down.sql"),
    },
    Migration {
        version: 2,
        name: "refresh_tokens",
        up: include_str!("../../db/auth/migrations/000002_refresh_tokens.up.sql"),
        down: include_str!("../../db/auth/migrations/000002_refresh_tokens.down.sql"),
    },
    Migration {
        version: 3,
        name: "roles",
        up: include_str!("../../db/auth/migrations/000003_roles.up.sql"),
        down: include_str!("../../db/auth/migrations/000003_roles.down.sql"),
    },
];

pub const NOTIFICATION: &[Migration] = &[
    Migration {
        version: 1,
        name: "notifications",
        up: include_str!("../../db/notification/migrations/000001_notifications.up.sql"),
        down: include_str!("../../db/notification/migrations/000001_notifications.down.sql"),
    },
    Migration {
        version: 2,
        name: "delivery_state",
        up: include_str!("../../db/notification/migrations/000002_delivery_state.up.sql"),
        down: include_str!("../../db/notification/migrations/000002_delivery_state.down.sql"),
    },
];

pub const TRANSFER: &[Migration] = &[
    Migration {
        version: 1,
        name: "transfers",
        up: include_str!("../../db/transfer/migrations/000001_transfers.up.sql"),
        down: include_str!("../../db/transfer/migrations/000001_transfers.down.sql"),
    },
    Migration {
        version: 2,
        name: "outbox",
        up: include_str!("../../db/transfer/migrations/000002_outbox.up.sql"),
        down: include_str!("../../db/transfer/migrations/000002_outbox.down.sql"),
    },
    Migration {
        version: 3,
        name: "trace_context",
        up: include_str!("../../db/transfer/migrations/000003_trace_context.up.sql"),
        down: include_str!("../../db/transfer/migrations/000003_trace_context.down.sql"),
    },
    Migration {
        version: 4,
        name: "risk",
        up: include_str!("../../db/transfer/migrations/000004_risk.up.sql"),
        down: include_str!("../../db/transfer/migrations/000004_risk.down.sql"),
    },
    Migration {
        version: 5,
        name: "audit_log",
        up: include_str!("../../db/transfer/migrations/000005_audit_log.up.sql"),
        down: include_str!("../../db/transfer/migrations/000005_audit_log.down.sql"),
    },
    Migration {
        version: 6,
        name: "outbox_published_idx",
        up: include_str!("../../db/transfer/migrations/000006_outbox_published_idx.up.sql"),
        down: include_str!("../../db/transfer/migrations/000006_outbox_published_idx.down.sql"),
    },
];

pub const WALLET: &[Migration] = &[
    Migration {
        version: 1,
        name: "init_ledger",
        up: include_str!("../../db/wallet/migrations/000001_init_ledger.up.sql"),
        down: include_str!("../../db/wallet/migrations/000001_init_ledger.down.sql"),
    },
    Migration {
        version: 2,
        name: "wallets",
        up: include_str!("../../db/wallet/migrations/000002_wallets.up.sql"),
        down: include_str!("../../db/wallet/migrations/000002_wallets.down.sql"),
    },
    Migration {
        version: 3,
        name: "idempotency_keys",
        up: include_str!("../../db/wallet/migrations/000003_idempotency_keys.up.sql"),
        down: include_str!("../../db/wallet/migrations/000003_idempotency_keys.down.sql"),
    },
    Migration {
        version: 4,
        name: "outbox",
        up: include_str!("../../db/wallet/migrations/000004_outbox.up.sql"),
        down: include_str!("../../db/wallet/migrations/000004_outbox.down.sql"),
    },
    Migration {
        version: 5,
        name: "holds",
        up: include_str!("../../db/wallet/migrations/000005_holds.up.sql"),
        down: include_str!("../../db/wallet/migrations/000005_holds.down.sql"),
    },
    Migration {
        version: 6,
        name: "trace_context",
        up: include_str!("../../db/wallet/migrations/000006_trace_context.up.sql"),
        down: include_str!("../../db/wallet/migrations/000006_trace_context.down.sql"),
    },
    Migration {
        version: 7,
        name: "fx",
        up: include_str!("../../db/wallet/migrations/000007_fx.up.sql"),
        down: include_str!("../../db/wallet/migrations/000007_fx.down.sql"),
    },
    Migration {
        version: 8,
        name: "job_runs",
        up: include_str!("../../db/wallet/migrations/000008_job_runs.up.sql"),
        down: include_str!("../../db/wallet/migrations/000008_job_runs.down.sql"),
    },
    Migration {
        version: 9,
        name: "append_only",
        up: include_str!("../../db/wallet/migrations/000009_append_only.up.sql"),
        down: include_str!("../../db/wallet/migrations/000009_append_only.down.sql"),
    },
    Migration {
        version: 10,
        name: "entries_by_time",
        up: include_str!("../../db/wallet/migrations/000010_entries_by_time.up.sql"),
        down: include_str!("../../db/wallet/migrations/000010_entries_by_time.down.sql"),
    },
    Migration {
        version: 11,
        name: "outbox_published_idx",
        up: include_str!("../../db/wallet/migrations/000011_outbox_published_idx.up.sql"),
        down: include_str!("../../db/wallet/migrations/000011_outbox_published_idx.down.sql"),
    },
];

pub const WEBHOOK: &[Migration] = &[Migration {
    version: 1,
    name: "webhooks",
    up: include_str!("../../db/webhook/migrations/000001_webhooks.up.sql"),
    down: include_str!("../../db/webhook/migrations/000001_webhooks.down.sql"),
}];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_expose_their_migrations_in_version_order() {
        let expected = [
            (Service::Auth, 3),
            (Service::Notification, 2),
            (Service::Transfer, 6),
            (Service::Wallet, 11),
            (Service::Webhook, 1),
        ];

        for (service, count) in expected {
            let set = migrations(service.as_str()).expect("a known service");
            assert_eq!(set.len(), count, "{}", service.as_str());
            for (index, migration) in set.iter().enumerate() {
                assert_eq!(migration.version, (index + 1) as i64);
                assert!(!migration.up.trim().is_empty());
                assert!(!migration.down.trim().is_empty());
            }
        }
        assert!(migrations("missing").is_none());
    }
}
