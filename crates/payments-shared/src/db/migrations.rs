//! Migration runner for the payments services, keeping golang-migrate's
//! `schema_migrations` table and locking behavior. Each service embeds its own
//! forward-only migrations from its `db/migrations` directory.

use std::{fmt, time::Duration};

use sqlx::{Acquire as _, PgConnection, PgPool};

const ADVISORY_LOCK_KEY: i64 = 0x006d_6967_7261_7465;
const LOCK_RETRY: Duration = Duration::from_millis(50);

/// One numbered migration pair from a service's `db/migrations`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub up: &'static str,
    pub down: &'static str,
}

/// Errors from applying or rolling back migrations.
#[derive(Debug)]
pub enum MigrateError {
    Database(sqlx::Error),
    Dirty(i64),
    InvalidVersion(i64),
    NoAppliedMigrations,
    UnknownMigration(i64),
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
