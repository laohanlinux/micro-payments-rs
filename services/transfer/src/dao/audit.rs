//! A record of sensitive actions in the service's own `audit_log` table.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, PgExecutor};

use payments_shared::platform::{errors::AppError, request_context};

const LIST_AUDIT: &str = r#"
SELECT * FROM audit_log
WHERE ($1 = '' OR position(lower($1) in lower(actor || ' ' || action || ' ' || target)) > 0)
  AND ($2 = '' OR action = $2)
  AND ($3::timestamptz IS NULL OR at >= $3)
  AND ($4::timestamptz IS NULL OR at <= $4)
ORDER BY at DESC, id DESC
LIMIT $5
"#;

const LIST_AUDIT_AFTER: &str = r#"
SELECT * FROM audit_log
WHERE ($1 = '' OR position(lower($1) in lower(actor || ' ' || action || ' ' || target)) > 0)
  AND ($2 = '' OR action = $2)
  AND ($3::timestamptz IS NULL OR at >= $3)
  AND ($4::timestamptz IS NULL OR at <= $4)
  AND (at, id) < ($5, $6)
ORDER BY at DESC, id DESC
LIMIT $7
"#;

/// One row of the audit log, as the admin API reads it.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct AuditLogRow {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub details: Value,
    pub client: String,
    pub request_id: String,
    pub trace_id: String,
}

pub async fn list_audit<'e, E>(
    executor: E,
    query: &str,
    action: &str,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    after: Option<(DateTime<Utc>, i64)>,
    limit: i64,
) -> sqlx::Result<Vec<AuditLogRow>>
where
    E: PgExecutor<'e>,
{
    match after {
        Some((at, id)) => {
            sqlx::query_as::<_, AuditLogRow>(LIST_AUDIT_AFTER)
                .bind(query)
                .bind(action)
                .bind(from)
                .bind(to)
                .bind(at)
                .bind(id)
                .bind(limit)
                .fetch_all(executor)
                .await
        }
        None => {
            sqlx::query_as::<_, AuditLogRow>(LIST_AUDIT)
                .bind(query)
                .bind(action)
                .bind(from)
                .bind(to)
                .bind(limit)
                .fetch_all(executor)
                .await
        }
    }
}

/// One sensitive action.
#[derive(Debug, Clone)]
pub struct Event {
    /// Who: a user's ID.
    pub actor: String,
    /// What, like `transfer.approve`.
    pub action: String,
    /// To what: a transfer's ID, say.
    pub target: String,
    /// Anything else worth keeping, as JSON.
    pub details: Value,
    /// From where: the service that called us.
    pub client: String,
    pub request_id: String,
    pub trace_id: String,
}

impl Event {
    pub fn new(
        actor: impl Into<String>,
        action: impl Into<String>,
        target: impl Into<String>,
        details: Value,
    ) -> Self {
        Self {
            actor: actor.into(),
            action: action.into(),
            target: target.into(),
            details,
            client: String::new(),
            request_id: String::new(),
            trace_id: String::new(),
        }
    }
}

/// Adds `event` to the audit log in the transaction that does the action, so
/// the action and its record commit together, or not at all.
pub async fn record<'e, E>(executor: E, event: Event) -> Result<(), AppError>
where
    E: PgExecutor<'e>,
{
    let action = event.action.clone();
    let current = request_context::current();
    let client = if event.client.is_empty() {
        current
            .as_ref()
            .map(|context| context.peer.clone())
            .unwrap_or_default()
    } else {
        event.client
    };
    let request_id = if event.request_id.is_empty() {
        current
            .as_ref()
            .map(|context| context.request_id.clone())
            .unwrap_or_default()
    } else {
        event.request_id
    };
    let trace_id = if event.trace_id.is_empty() {
        current
            .as_ref()
            .and_then(|context| context.trace.as_ref())
            .map(|trace| trace.trace_id_hex())
            .unwrap_or_default()
    } else {
        event.trace_id
    };
    sqlx::query(
        "INSERT INTO audit_log (actor, action, target, details, client, request_id, trace_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(event.actor)
    .bind(event.action)
    .bind(event.target)
    .bind(event.details)
    .bind(client)
    .bind(request_id)
    .bind(trace_id)
    .execute(executor)
    .await
    .map_err(|error| AppError::internal(error).context(format!("audit {action}")))?;
    Ok(())
}
