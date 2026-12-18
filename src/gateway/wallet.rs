//! The wallet's routes over rust-micro gRPC. This only translates protobuf
//! to the public JSON.

use std::time::Duration;

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use chrono::{DateTime, Utc};
use prost_types::Timestamp;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::{
    gateway::errors::from_rpc,
    platform::{
        errors::AppError,
        http::{decode_json, error_response, json_response},
        request_context,
    },
    wallet::grpc::{WalletServiceClient, pb},
};

const WALLET_DEADLINE: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct WalletAPI {
    client: Option<WalletServiceClient>,
}

impl WalletAPI {
    pub fn new(client: Option<WalletServiceClient>) -> Self {
        Self { client }
    }

    fn client(&self) -> Result<&WalletServiceClient, AppError> {
        self.client.as_ref().ok_or_else(|| {
            AppError::internal(std::io::Error::other("wallet client is not configured"))
        })
    }
}

#[derive(Clone, Serialize)]
struct MoneyJson {
    amount: i64,
    currency: String,
}

#[derive(Serialize)]
struct WalletJson {
    id: String,
    owner_id: String,
    currency: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct BalanceJson {
    wallet_id: String,
    balance: MoneyJson,
}

#[derive(Serialize)]
struct DepositJson {
    transaction_id: String,
    wallet_id: String,
    amount: MoneyJson,
    created_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateWalletRequest {
    currency: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoneyRequest {
    amount: i64,
    currency: String,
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
    ctx.set_deadline(WALLET_DEADLINE);
    ctx
}

fn to_money(money: Option<&pb::Money>) -> MoneyJson {
    match money {
        Some(money) => MoneyJson {
            amount: money.amount_minor,
            currency: money.currency.clone(),
        },
        None => MoneyJson {
            amount: 0,
            currency: String::new(),
        },
    }
}

fn to_timestamp(value: Option<Timestamp>) -> DateTime<Utc> {
    value
        .and_then(|time| {
            DateTime::from_timestamp(time.seconds, u32::try_from(time.nanos).unwrap_or(0))
        })
        .unwrap_or_default()
}

fn to_wallet(wallet: Option<pb::Wallet>) -> WalletJson {
    match wallet {
        Some(wallet) => WalletJson {
            id: wallet.id,
            owner_id: wallet.owner_id,
            currency: wallet.currency,
            created_at: to_timestamp(wallet.create_time),
        },
        None => WalletJson {
            id: String::new(),
            owner_id: String::new(),
            currency: String::new(),
            created_at: DateTime::default(),
        },
    }
}

pub async fn create(
    State(api): State<Arc<WalletAPI>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request = match decode_json::<CreateWalletRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match client
        .create_wallet(
            &call_context(&headers),
            &pb::CreateWalletRequest {
                currency: request.currency,
            },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return error_response(&from_rpc(error), None),
    };
    let wallet = to_wallet(response.wallet);
    let mut response = json_response(StatusCode::CREATED, &wallet);
    if let Ok(value) = header::HeaderValue::from_str(&format!("/v1/wallets/{}", wallet.id)) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

pub async fn get(
    State(api): State<Arc<WalletAPI>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match client
        .get_wallet(
            &call_context(&headers),
            &pb::GetWalletRequest { wallet_id: id },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return error_response(&from_rpc(error), None),
    };
    json_response(StatusCode::OK, &to_wallet(response.wallet))
}

pub async fn balance(
    State(api): State<Arc<WalletAPI>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match client
        .get_balance(
            &call_context(&headers),
            &pb::GetBalanceRequest { wallet_id: id },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return error_response(&from_rpc(error), None),
    };
    json_response(
        StatusCode::OK,
        &BalanceJson {
            wallet_id: response.wallet_id,
            balance: to_money(response.balance.as_ref()),
        },
    )
}

pub async fn deposit(
    State(api): State<Arc<WalletAPI>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let amount = match decode_json::<MoneyRequest>(&body) {
        Ok(amount) => amount,
        Err(error) => return error_response(&error, None),
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let response = match client
        .deposit(
            &call_context(&headers),
            &pb::DepositRequest {
                idempotency_key,
                wallet_id: id,
                amount: Some(pb::Money {
                    amount_minor: amount.amount,
                    currency: amount.currency,
                }),
            },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return error_response(&from_rpc(error), None),
    };
    json_response(
        StatusCode::CREATED,
        &DepositJson {
            transaction_id: response.transaction_id,
            wallet_id: response.wallet_id,
            amount: to_money(response.amount.as_ref()),
            created_at: to_timestamp(response.create_time),
        },
    )
}
