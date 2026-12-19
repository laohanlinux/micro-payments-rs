//! Read-only audit log views for auth and transfer.

use std::collections::HashMap;

use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{DateTime, Utc};
use payments_shared::{
    platform::{
        authn::Role,
        errors::Validation,
        http::{error_response, query_int},
    },
    proto::generated::{auth::v1 as auth_pb, transfer::v1 as transfer_pb},
};
use serde::Serialize;
use serde_json::Value;

use crate::{app::AppState, errors::from_rpc, session};

#[derive(Serialize)]
struct AuditListResponse {
    entries: Vec<AuditEntryJson>,
    next_cursor: String,
}

#[derive(Serialize)]
struct AuditEntryJson {
    id: String,
    at: DateTime<Utc>,
    actor: String,
    action: String,
    target: String,
    details: Value,
    client: String,
    request_id: String,
    trace_id: String,
}

fn parse_details(raw: &str) -> Value {
    let raw = raw.trim();
    if raw.is_empty() {
        return Value::Null;
    }
    serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()))
}

fn auth_entry(entry: auth_pb::AuditLogEntry) -> AuditEntryJson {
    AuditEntryJson {
        id: entry.id.to_string(),
        at: session::datetime(entry.at),
        actor: entry.actor,
        action: entry.action,
        target: entry.target,
        details: parse_details(&entry.details),
        client: entry.client,
        request_id: entry.request_id,
        trace_id: entry.trace_id,
    }
}

fn transfer_entry(entry: transfer_pb::AuditLogEntry) -> AuditEntryJson {
    AuditEntryJson {
        id: entry.id.to_string(),
        at: session::datetime(entry.at),
        actor: entry.actor,
        action: entry.action,
        target: entry.target,
        details: parse_details(&entry.details),
        client: entry.client,
        request_id: entry.request_id,
        trace_id: entry.trace_id,
    }
}

pub async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match session::session(&state, &headers) {
        Ok(session) => session,
        Err(error) => return error_response(&error, None),
    };
    if let Err(error) = session::require_role(&session, Role::Admin) {
        return error_response(&error, None);
    }
    let source = query.get("source").map(String::as_str).unwrap_or("auth");
    if !matches!(source, "auth" | "transfer") {
        let mut validation = Validation::new();
        validation.add("source", "must be auth or transfer");
        return error_response(&validation.finish().expect("a recorded field"), None);
    }
    let limit = match query_int(query.get("limit").map(String::as_str), "limit", 0) {
        Ok(limit) => limit,
        Err(error) => return error_response(&error, None),
    };
    let Ok(limit) = i32::try_from(limit) else {
        let mut validation = Validation::new();
        validation.add("limit", "must be between 1 and 100");
        return error_response(&validation.finish().expect("a recorded field"), None);
    };
    let text = query.get("query").cloned().unwrap_or_default();
    let cursor = query.get("cursor").cloned().unwrap_or_default();
    let context = session::call_context(&headers, Some(&session.token));

    let (entries, next_cursor) = if source == "auth" {
        let client = match session::auth_client(&state) {
            Ok(client) => client,
            Err(error) => return error_response(&error, None),
        };
        let response = match client
            .list_audit_log(
                &context,
                &auth_pb::ListAuditLogRequest {
                    query: text,
                    cursor,
                    limit,
                },
            )
            .await
        {
            Ok(response) => response,
            Err(error) => return error_response(&from_rpc(error), None),
        };
        (
            response.entries.into_iter().map(auth_entry).collect(),
            response.next_cursor,
        )
    } else {
        let client = match session::transfer_client(&state) {
            Ok(client) => client,
            Err(error) => return error_response(&error, None),
        };
        let response = match client
            .list_audit_log(
                &context,
                &transfer_pb::ListAuditLogRequest {
                    query: text,
                    cursor,
                    limit,
                },
            )
            .await
        {
            Ok(response) => response,
            Err(error) => return error_response(&from_rpc(error), None),
        };
        (
            response.entries.into_iter().map(transfer_entry).collect(),
            response.next_cursor,
        )
    };

    session::json_no_store(
        StatusCode::OK,
        &AuditListResponse {
            entries,
            next_cursor,
        },
    )
}
