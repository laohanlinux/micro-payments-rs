//! The wallet's routes over rust-micro gRPC. This only translates protobuf
//! to the public JSON.

use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use chrono::{DateTime, SecondsFormat, Utc};
use prost_types::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::rpc_error;
use payments_shared::{
    money::{Currency, Money as FxMoney, format as fx_format},
    platform::{
        errors::AppError,
        http::{csv_response, decode_json, error_response, json_response, query_int},
        idempotency, request_context, rpc,
    },
    proto::generated::{services::WalletServiceClient, wallet::v1 as pb},
};

const WALLET_DEADLINE: Duration = Duration::from_secs(3);
const REPORT_DEADLINE: Duration = Duration::from_secs(60);
const DEFAULT_PAGE_SIZE: i64 = 20;
const STATEMENT_HEADER: [&str; 6] = [
    "date",
    "description",
    "amount",
    "balance",
    "currency",
    "transaction_id",
];

fn formatted(amount: i64, currency: &str) -> Result<String, AppError> {
    let currency = Currency::try_from(currency)
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
    fx_format(FxMoney::new(amount, currency))
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))
}

fn cell(value: &str) -> String {
    match value.chars().next() {
        Some(first) if "=+-@\t\r".contains(first) => format!("'{value}"),
        _ => value.to_owned(),
    }
}

fn statement_record(line: &pb::StatementLine) -> Result<Vec<String>, AppError> {
    let amount = formatted(line.amount_minor, &line.currency)?;
    let balance = formatted(line.balance_minor, &line.currency)?;
    Ok(vec![
        to_timestamp(line.posted_at).to_rfc3339_opts(SecondsFormat::Secs, true),
        cell(&line.description),
        amount,
        balance,
        line.currency.clone(),
        line.transaction_id.clone(),
    ])
}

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

#[derive(Serialize)]
struct EntryJson {
    id: i64,
    transaction_id: String,
    direction: String,
    amount: MoneyJson,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct EntriesJson {
    entries: Vec<EntryJson>,
    #[serde(skip_serializing_if = "String::is_empty")]
    next_cursor: String,
}

#[derive(Serialize)]
struct QuoteJson {
    id: String,
    sell: MoneyJson,
    buy: MoneyJson,
    fee: MoneyJson,
    rate: String,
    expires_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transaction_id: Option<String>,
}

#[derive(Serialize)]
struct ConversionJson {
    /// The transaction that posted the conversion.
    id: String,
    quote_id: String,
    sell: MoneyJson,
    buy: MoneyJson,
    fee: MoneyJson,
    rate: String,
    status: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct ConversionsJson {
    conversions: Vec<ConversionJson>,
    #[serde(skip_serializing_if = "String::is_empty")]
    next_cursor: String,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuoteRequest {
    from: String,
    to: String,
    sell_amount: i64,
    buy_amount: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvertRequest {
    quote_id: Uuid,
}

fn call_context(headers: &HeaderMap, deadline: Duration) -> rust_micro::Context {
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
    ctx.set_deadline(deadline);
    ctx
}

fn with_replay(mut response: Response, ctx: &rust_micro::Context) -> Response {
    if ctx.response_value(idempotency::REPLAYED_HEADER).as_deref() == Some("true") {
        response.headers_mut().insert(
            header::HeaderName::from_static("idempotent-replayed"),
            header::HeaderValue::from_static("true"),
        );
    }
    response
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

fn to_entry(entry: pb::Entry) -> EntryJson {
    EntryJson {
        id: entry.id,
        transaction_id: entry.transaction_id,
        direction: entry.direction,
        amount: to_money(entry.amount.as_ref()),
        created_at: to_timestamp(entry.create_time),
    }
}

fn to_conversion(conversion: pb::Conversion) -> ConversionJson {
    ConversionJson {
        id: conversion.transaction_id,
        quote_id: conversion.quote_id,
        sell: to_money(conversion.sell.as_ref()),
        buy: to_money(conversion.buy.as_ref()),
        fee: to_money(conversion.fee.as_ref()),
        rate: conversion.rate,
        status: conversion.status,
        created_at: to_timestamp(conversion.create_time),
    }
}

fn to_quote(quote: Option<pb::Quote>) -> QuoteJson {
    match quote {
        Some(quote) => QuoteJson {
            id: quote.id,
            sell: to_money(quote.sell.as_ref()),
            buy: to_money(quote.buy.as_ref()),
            fee: to_money(quote.fee.as_ref()),
            rate: quote.rate,
            expires_at: to_timestamp(quote.expires_at),
            transaction_id: (!quote.transaction_id.is_empty()).then_some(quote.transaction_id),
        },
        None => QuoteJson {
            id: String::new(),
            sell: to_money(None),
            buy: to_money(None),
            fee: to_money(None),
            rate: String::new(),
            expires_at: DateTime::default(),
            transaction_id: None,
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
    let response = match rpc::check(
        client
            .create_wallet(
                &call_context(&headers, WALLET_DEADLINE),
                &pb::CreateWalletRequest {
                    currency: request.currency,
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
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
    let response = match rpc::check(
        client
            .get_wallet(
                &call_context(&headers, WALLET_DEADLINE),
                &pb::GetWalletRequest { wallet_id: id },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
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
    let response = match rpc::check(
        client
            .get_balance(
                &call_context(&headers, WALLET_DEADLINE),
                &pb::GetBalanceRequest { wallet_id: id },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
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
    let ctx = call_context(&headers, WALLET_DEADLINE);
    let response = match rpc::check(
        client
            .deposit(
                &ctx,
                &pb::DepositRequest {
                    idempotency_key,
                    wallet_id: id,
                    amount: Some(pb::Money {
                        amount_minor: amount.amount,
                        currency: amount.currency,
                    }),
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    let response = json_response(
        StatusCode::CREATED,
        &DepositJson {
            transaction_id: response.transaction_id,
            wallet_id: response.wallet_id,
            amount: to_money(response.amount.as_ref()),
            created_at: to_timestamp(response.create_time),
        },
    );
    with_replay(response, &ctx)
}

pub async fn entries(
    State(api): State<Arc<WalletAPI>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let limit = match query_int(
        query.get("limit").map(String::as_str),
        "limit",
        DEFAULT_PAGE_SIZE,
    ) {
        Ok(limit) => limit,
        Err(error) => return error_response(&error, None),
    };
    let cursor = query.get("cursor").cloned().unwrap_or_default();
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match rpc::check(
        client
            .list_entries(
                &call_context(&headers, WALLET_DEADLINE),
                &pb::ListEntriesRequest {
                    wallet_id: id,
                    cursor,
                    limit,
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    json_response(
        StatusCode::OK,
        &EntriesJson {
            entries: response.entries.into_iter().map(to_entry).collect(),
            next_cursor: response.next_cursor,
        },
    )
}

pub async fn statement(
    State(api): State<Arc<WalletAPI>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let from = query.get("from").cloned().unwrap_or_default();
    let to = query.get("to").cloned().unwrap_or_default();
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match rpc::check(
        client
            .get_statement(
                &call_context(&headers, REPORT_DEADLINE),
                &pb::GetStatementRequest {
                    wallet_id: id,
                    from: from.clone(),
                    to: to.clone(),
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    let mut records = vec![
        STATEMENT_HEADER
            .iter()
            .map(|field| (*field).to_owned())
            .collect::<Vec<_>>(),
    ];
    for line in response.lines {
        match statement_record(&line) {
            Ok(record) => records.push(record),
            Err(error) => return error_response(&error, None),
        }
    }
    csv_response(records, &format!("statement-{from}-to-{to}.csv"))
}

pub async fn quote(State(api): State<Arc<WalletAPI>>, headers: HeaderMap, body: Bytes) -> Response {
    let request = match decode_json::<QuoteRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match rpc::check(
        client
            .quote(
                &call_context(&headers, WALLET_DEADLINE),
                &pb::QuoteRequest {
                    from_currency: request.from,
                    to_currency: request.to,
                    sell_amount_minor: request.sell_amount,
                    buy_amount_minor: request.buy_amount,
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    json_response(StatusCode::CREATED, &to_quote(response.quote))
}

pub async fn convert(
    State(api): State<Arc<WalletAPI>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request = match decode_json::<ConvertRequest>(&body) {
        Ok(request) => request,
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
    let ctx = call_context(&headers, WALLET_DEADLINE);
    let response = match rpc::check(
        client
            .convert(
                &ctx,
                &pb::ConvertRequest {
                    idempotency_key,
                    quote_id: request.quote_id.to_string(),
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    let response = json_response(StatusCode::CREATED, &to_quote(response.quote));
    with_replay(response, &ctx)
}

pub async fn conversions(
    State(api): State<Arc<WalletAPI>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let limit = match query_int(
        query.get("limit").map(String::as_str),
        "limit",
        DEFAULT_PAGE_SIZE,
    ) {
        Ok(limit) => limit,
        Err(error) => return error_response(&error, None),
    };
    let cursor = query.get("cursor").cloned().unwrap_or_default();
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match rpc::check(
        client
            .list_conversions(
                &call_context(&headers, WALLET_DEADLINE),
                &pb::ListConversionsRequest { cursor, limit },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    json_response(
        StatusCode::OK,
        &ConversionsJson {
            conversions: response
                .conversions
                .into_iter()
                .map(to_conversion)
                .collect(),
            next_cursor: response.next_cursor,
        },
    )
}
