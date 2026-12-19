//! The transfer's routes over rust-micro gRPC. This only translates protobuf
//! to the public JSON.

use std::{sync::Arc, time::Duration};

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use chrono::{DateTime, Utc};
use prost_types::Timestamp;
use serde::{Deserialize, Serialize};

use crate::errors::from_rpc;
use micro_payments_rs::{
    platform::{
        errors::AppError,
        http::{decode_json, error_response, json_response},
        idempotency, request_context,
    },
    proto::generated::{services::TransferServiceClient, transfer::v1 as pb},
};

const TRANSFER_DEADLINE: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct TransferAPI {
    client: Option<TransferServiceClient>,
}

impl TransferAPI {
    pub fn new(client: Option<TransferServiceClient>) -> Self {
        Self { client }
    }

    fn client(&self) -> Result<&TransferServiceClient, AppError> {
        self.client.as_ref().ok_or_else(|| {
            AppError::internal(std::io::Error::other("transfer client is not configured"))
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRequest {
    from: String,
    to: String,
    amount: i64,
    currency: String,
}

#[derive(Serialize)]
struct TransferJson {
    id: String,
    from: String,
    to: String,
    amount: i64,
    currency: String,
    state: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    failure_reason: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn call_context(headers: &HeaderMap) -> rust_micro::Context {
    let mut ctx = rust_micro::Context::new(rust_micro::util::unique_id(""));
    if let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        ctx.set_value("Authorization", value);
    }
    if let Some(current) = request_context::current() {
        if !current.request_id.is_empty() {
            ctx.set_value("x-request-id", current.request_id);
        }
        if let Some(trace) = current.trace {
            ctx.set_value("traceparent", trace.traceparent());
        }
    }
    ctx.set_deadline(TRANSFER_DEADLINE);
    ctx
}

fn unauthorized(error: rust_micro::Error) -> Response {
    let status = error.code;
    let detail = error.detail.clone();
    let error = from_rpc(error);
    let mut response = error_response(&error, None);
    if status == 401 {
        let challenge = if detail.contains("missing bearer token") {
            "Bearer"
        } else {
            "Bearer error=\"invalid_token\""
        };
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static(challenge),
        );
    }
    response
}

fn rpc_error(error: rust_micro::Error) -> Response {
    if error.code == 401 {
        unauthorized(error)
    } else {
        error_response(&from_rpc(error), None)
    }
}

fn with_replay(mut response: Response, ctx: &rust_micro::Context) -> Response {
    if ctx.response_value(idempotency::REPLAYED_HEADER).as_deref() == Some("true") {
        response.headers_mut().insert(
            header::HeaderName::from_static("idempotent-replayed"),
            HeaderValue::from_static("true"),
        );
    }
    response
}

fn to_timestamp(value: Option<Timestamp>) -> DateTime<Utc> {
    value
        .and_then(|time| {
            DateTime::from_timestamp(time.seconds, u32::try_from(time.nanos).unwrap_or(0))
        })
        .unwrap_or_default()
}

fn to_transfer(transfer: Option<pb::Transfer>) -> TransferJson {
    match transfer {
        Some(transfer) => TransferJson {
            id: transfer.id,
            from: transfer.from_wallet_id,
            to: transfer.to_wallet_id,
            amount: transfer.amount,
            currency: transfer.currency,
            state: transfer.state,
            failure_reason: transfer.failure_reason,
            created_at: to_timestamp(transfer.created_at),
            updated_at: to_timestamp(transfer.updated_at),
        },
        None => TransferJson {
            id: String::new(),
            from: String::new(),
            to: String::new(),
            amount: 0,
            currency: String::new(),
            state: String::new(),
            failure_reason: String::new(),
            created_at: DateTime::default(),
            updated_at: DateTime::default(),
        },
    }
}

fn accepted(transfer: &TransferJson, ctx: &rust_micro::Context) -> Response {
    let mut response = json_response(StatusCode::ACCEPTED, transfer);
    if let Ok(value) = HeaderValue::from_str(&format!("/v1/transfers/{}", transfer.id)) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    with_replay(response, ctx)
}

pub async fn create(
    State(api): State<Arc<TransferAPI>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request = match decode_json::<CreateRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let key = headers
        .get(idempotency::KEY_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if key.is_empty() || key.len() > 255 {
        return error_response(&idempotency::key_required(), None);
    }
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let ctx = call_context(&headers);
    let response = match client
        .create_transfer(
            &ctx,
            &pb::CreateTransferRequest {
                idempotency_key: key,
                from_wallet_id: request.from,
                to_wallet_id: request.to,
                amount: request.amount,
                currency: request.currency,
            },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    accepted(&to_transfer(response.transfer), &ctx)
}

pub async fn get(
    State(api): State<Arc<TransferAPI>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match client
        .get_transfer(
            &call_context(&headers),
            &pb::GetTransferRequest { transfer_id: id },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    json_response(StatusCode::OK, &to_transfer(response.transfer))
}
