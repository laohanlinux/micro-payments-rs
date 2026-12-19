//! Transactional outbox events for the transfer saga.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgExecutor;
use uuid::Uuid;

const INSERT_OUTBOX_EVENT: &str = r#"
INSERT INTO outbox (event_id, subject, payload, trace_context)
VALUES ($1, $2, $3::json, $4)
"#;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InsertOutboxEventParams {
    pub event_id: Uuid,
    pub subject: String,
    /// Exact JSON text stored in the `json` column without key reordering.
    pub payload: String,
    pub trace_context: Value,
}

pub async fn insert_outbox_event<'e, E>(
    executor: E,
    params: InsertOutboxEventParams,
) -> sqlx::Result<()>
where
    E: PgExecutor<'e>,
{
    sqlx::query(INSERT_OUTBOX_EVENT)
        .bind(params.event_id)
        .bind(params.subject)
        .bind(params.payload)
        .bind(params.trace_context)
        .execute(executor)
        .await?;
    Ok(())
}
