//! Transfer review queue and verdict endpoints.

use std::collections::HashMap;

use axum::{
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{DateTime, Utc};
use payments_shared::{
    platform::{
        authn::Role,
        errors::{AppError, Validation},
        http::{decode_json, error_response, query_int},
        rpc,
    },
    proto::generated::transfer::v1 as pb,
};
use serde::{Deserialize, Serialize};

use crate::{app::AppState, middleware, session};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteBody {
    note: String,
}

#[derive(Serialize)]
pub(crate) struct ReviewListResponse {
    pub(crate) transfers: Vec<ReviewTransferJson>,
    pub(crate) next_cursor: String,
}

#[derive(Serialize)]
pub(crate) struct ReviewTransferJson {
    id: String,
    user_id: String,
    from_wallet_id: String,
    to_wallet_id: String,
    amount: i64,
    currency: String,
    state: String,
    failure_reason: String,
    risk_reasons: Vec<String>,
    review_requested_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct TransferResponse {
    transfer: TransferJson,
}

#[derive(Serialize)]
struct TransferJson {
    id: String,
    from_wallet_id: String,
    to_wallet_id: String,
    amount: i64,
    currency: String,
    state: String,
    failure_reason: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct ReviewDetailJson {
    id: String,
    user_id: String,
    from_wallet_id: String,
    to_wallet_id: String,
    amount: i64,
    currency: String,
    state: String,
    failure_reason: String,
    risk_reasons: Vec<String>,
    review_requested_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    risk_decisions: Vec<RiskDecisionJson>,
    steps: Vec<TransferStepJson>,
}

#[derive(Serialize)]
struct RiskDecisionJson {
    decision: String,
    reasons: Vec<String>,
    decided_by: String,
    note: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct TransferStepJson {
    step: String,
    outcome: String,
    detail: String,
    created_at: DateTime<Utc>,
}

fn internal(message: &str) -> AppError {
    AppError::internal(std::io::Error::other(message))
}

fn from_pb_transfer(transfer: pb::Transfer) -> TransferJson {
    TransferJson {
        id: transfer.id,
        from_wallet_id: transfer.from_wallet_id,
        to_wallet_id: transfer.to_wallet_id,
        amount: transfer.amount,
        currency: transfer.currency,
        state: transfer.state,
        failure_reason: transfer.failure_reason,
        created_at: session::datetime(transfer.created_at),
        updated_at: session::datetime(transfer.updated_at),
    }
}

pub(crate) fn from_pb_review(item: pb::ReviewTransfer) -> Result<ReviewTransferJson, AppError> {
    let transfer = item
        .transfer
        .ok_or_else(|| internal("review transfer is missing"))?;
    Ok(ReviewTransferJson {
        id: transfer.id,
        user_id: item.user_id,
        from_wallet_id: transfer.from_wallet_id,
        to_wallet_id: transfer.to_wallet_id,
        amount: transfer.amount,
        currency: transfer.currency,
        state: transfer.state,
        failure_reason: transfer.failure_reason,
        risk_reasons: item.risk_reasons,
        review_requested_at: session::datetime(item.review_requested_at),
        created_at: session::datetime(transfer.created_at),
        updated_at: session::datetime(transfer.updated_at),
    })
}

fn from_pb_detail(detail: pb::ReviewTransferDetail) -> Result<ReviewDetailJson, AppError> {
    let transfer = detail
        .transfer
        .ok_or_else(|| internal("review detail is missing transfer"))?;
    Ok(ReviewDetailJson {
        id: transfer.id,
        user_id: detail.user_id,
        from_wallet_id: transfer.from_wallet_id,
        to_wallet_id: transfer.to_wallet_id,
        amount: transfer.amount,
        currency: transfer.currency,
        state: transfer.state,
        failure_reason: transfer.failure_reason,
        risk_reasons: detail.risk_reasons,
        review_requested_at: session::datetime(detail.review_requested_at),
        created_at: session::datetime(transfer.created_at),
        updated_at: session::datetime(transfer.updated_at),
        risk_decisions: detail
            .risk_decisions
            .into_iter()
            .map(|decision| RiskDecisionJson {
                decision: decision.decision,
                reasons: decision.reasons,
                decided_by: decision.decided_by,
                note: decision.note,
                created_at: session::datetime(decision.created_at),
            })
            .collect(),
        steps: detail
            .steps
            .into_iter()
            .map(|step| TransferStepJson {
                step: step.step,
                outcome: step.outcome,
                detail: step.detail,
                created_at: session::datetime(step.created_at),
            })
            .collect(),
    })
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
    if let Err(error) = session::require_role(&session, Role::Reviewer) {
        return error_response(&error, None);
    }
    let client = match session::transfer_client(&state) {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let limit = match query_int(query.get("limit").map(String::as_str), "limit", 0) {
        Ok(limit) => limit,
        Err(error) => return error_response(&error, None),
    };
    let Ok(limit) = i32::try_from(limit) else {
        let mut validation = Validation::new();
        validation.add("limit", "must be between 1 and 100");
        return error_response(&validation.finish().expect("a recorded field"), None);
    };
    let cursor = query.get("cursor").cloned().unwrap_or_default();
    let response = match rpc::check(
        client
            .list_review_transfers(
                &session::call_context(&headers, Some(&session.token)),
                &pb::ListReviewTransfersRequest { cursor, limit },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    let transfers = match response
        .transfers
        .into_iter()
        .map(from_pb_review)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(transfers) => transfers,
        Err(error) => return error_response(&error, None),
    };
    session::json_no_store(
        StatusCode::OK,
        &ReviewListResponse {
            transfers,
            next_cursor: response.next_cursor,
        },
    )
}

pub async fn approve(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    review_action(state, id, request, true).await
}

pub async fn reject(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    review_action(state, id, request, false).await
}

pub async fn detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let session = match session::session(&state, &headers) {
        Ok(session) => session,
        Err(error) => return error_response(&error, None),
    };
    if let Err(error) = session::require_role(&session, Role::Reviewer) {
        return error_response(&error, None);
    }
    let client = match session::transfer_client(&state) {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match rpc::check(
        client
            .get_review_transfer_detail(
                &session::call_context(&headers, Some(&session.token)),
                &pb::GetReviewTransferDetailRequest { transfer_id: id },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    let Some(detail) = response.detail else {
        return error_response(&internal("review detail is missing"), None);
    };
    match from_pb_detail(detail) {
        Ok(detail) => session::json_no_store(StatusCode::OK, &detail),
        Err(error) => error_response(&error, None),
    }
}

async fn review_action(state: AppState, id: String, request: Request, approve: bool) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;
    if let Err(error) = session::require_csrf(&state, &headers) {
        return error_response(&error, None);
    }
    let session = match session::session(&state, &headers) {
        Ok(session) => session,
        Err(error) => return error_response(&error, None),
    };
    if let Err(error) = session::require_role(&session, Role::Reviewer) {
        return error_response(&error, None);
    }
    let bytes = match middleware::read_body(body).await {
        Ok(bytes) => bytes,
        Err(error) => return error_response(&error, None),
    };
    let payload: NoteBody = match decode_json(&bytes) {
        Ok(payload) => payload,
        Err(error) => return error_response(&error, None),
    };
    if payload.note.trim().is_empty() {
        let mut validation = Validation::new();
        validation.add("note", "is required: say why");
        return error_response(&validation.finish().expect("a recorded field"), None);
    }
    let client = match session::transfer_client(&state) {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let ctx = session::call_context(&headers, Some(&session.token));
    let transfer = if approve {
        rpc::check(
            client
                .approve_transfer(
                    &ctx,
                    &pb::ApproveTransferRequest {
                        transfer_id: id,
                        note: payload.note,
                    },
                )
                .await,
        )
        .map(|response| response.transfer)
    } else {
        rpc::check(
            client
                .reject_transfer(
                    &ctx,
                    &pb::RejectTransferRequest {
                        transfer_id: id,
                        note: payload.note,
                    },
                )
                .await,
        )
        .map(|response| response.transfer)
    };
    match transfer {
        Ok(Some(transfer)) => session::json_no_store(
            StatusCode::OK,
            &TransferResponse {
                transfer: from_pb_transfer(transfer),
            },
        ),
        Ok(None) => error_response(&internal("review response has no transfer"), None),
        Err(error) => error_response(&error, None),
    }
}
