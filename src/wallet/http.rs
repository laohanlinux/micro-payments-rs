//! The wallet's HTTP API.

use std::{collections::HashMap, sync::Arc};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::Response,
    routing::{get, post},
};
use chrono::{DateTime, Months, NaiveDate, TimeZone as _, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    money::{Currency, Money as FxMoney, Rate, format as fx_format},
    platform::{
        authn::{self, Verifier},
        errors::{AppError, Validation},
        http::{decode_json, error_response, json_response, query_int},
        idempotency::{self, Key, Store as KeyStore},
    },
    wallet::{
        model::{Account, AccountBalance, Direction, Money, STATEMENT_HEADER},
        service::{DEFAULT_PAGE_SIZE, QuoteRequest, Service},
        store,
    },
};

struct Api {
    service: Service,
    keys: Arc<KeyStore>,
    verifier: Arc<Verifier>,
}

pub fn router(service: Service, keys: KeyStore, verifier: Verifier) -> Router {
    let api = Arc::new(Api {
        service,
        keys: Arc::new(keys),
        verifier: Arc::new(verifier),
    });
    let public = Router::new()
        .route("/v1/wallets", post(create_wallet))
        .route("/v1/wallets/{id}", get(get_wallet))
        .route("/v1/wallets/{id}/balance", get(get_balance))
        .route("/v1/wallets/{id}/deposits", post(deposit))
        .route("/v1/wallets/{id}/entries", get(list_entries))
        .route("/v1/wallets/{id}/statement.csv", get(statement))
        .route("/v1/transfers", post(transfer))
        .route("/v1/fx/quotes", post(quote))
        .route("/v1/fx/conversions", post(convert))
        .with_state(api.clone());
    let internal = Router::new()
        .route("/internal/trial-balance.csv", get(trial_balance))
        .with_state(api);
    public.merge(crate::platform::mtls::allow_router(internal, &["ops"]))
}

fn caller(api: &Api, headers: &HeaderMap) -> Result<Uuid, Response> {
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let token = authn::bearer(value);
    if token.is_empty() {
        return Err(unauthorized(&authn::missing_token(), "Bearer"));
    }
    match api.verifier.verify(token) {
        Ok(user) => Ok(user.id),
        Err(error) => Err(unauthorized(&error, "Bearer error=\"invalid_token\"")),
    }
}

fn unauthorized(error: &AppError, challenge: &'static str) -> Response {
    let mut response = error_response(error, None);
    response.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        header::HeaderValue::from_static(challenge),
    );
    response
}

#[derive(Serialize)]
struct WalletResponse {
    id: Uuid,
    owner_id: Option<Uuid>,
    currency: String,
    created_at: DateTime<Utc>,
}

impl From<Account> for WalletResponse {
    fn from(account: Account) -> Self {
        Self {
            id: account.id,
            owner_id: account.owner_id,
            currency: account.currency,
            created_at: account.created_at,
        }
    }
}

#[derive(Serialize)]
struct BalanceResponse {
    wallet_id: Uuid,
    balance: Money,
}

impl From<AccountBalance> for BalanceResponse {
    fn from(balance: AccountBalance) -> Self {
        Self {
            wallet_id: balance.account_id,
            balance: Money {
                amount: balance.balance,
                currency: balance.currency,
            },
        }
    }
}

#[derive(Serialize)]
struct DepositResponse {
    transaction_id: Uuid,
    wallet_id: Uuid,
    amount: Money,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct TransferResponse {
    transaction_id: Uuid,
    from: Uuid,
    to: Uuid,
    amount: Money,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct EntryResponse {
    id: i64,
    transaction_id: Uuid,
    direction: Direction,
    amount: Money,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct EntriesResponse {
    entries: Vec<EntryResponse>,
    #[serde(skip_serializing_if = "String::is_empty")]
    next_cursor: String,
}

#[derive(Serialize)]
struct QuoteResponse {
    id: Uuid,
    sell: Money,
    buy: Money,
    fee: Money,
    rate: Rate,
    expires_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transaction_id: Option<Uuid>,
}

impl From<crate::wallet::model::FxQuote> for QuoteResponse {
    fn from(quote: crate::wallet::model::FxQuote) -> Self {
        Self {
            id: quote.id,
            sell: Money {
                amount: quote.sell_amount,
                currency: quote.sell_currency.clone(),
            },
            buy: Money {
                amount: quote.buy_amount,
                currency: quote.buy_currency,
            },
            fee: Money {
                amount: quote.fee,
                currency: quote.sell_currency,
            },
            rate: quote.rate,
            expires_at: quote.expires_at,
            transaction_id: quote.transaction_id,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateWalletRequest {
    currency: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TransferRequest {
    from: String,
    to: String,
    amount: i64,
    currency: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ConvertRequest {
    quote_id: Uuid,
}

fn wallet_id(id: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(id).map_err(|_| store::wallet_not_found())
}

async fn create_wallet(State(api): State<Arc<Api>>, headers: HeaderMap, body: Bytes) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let request = match decode_json::<CreateWalletRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    match api
        .service
        .create_wallet(&caller.to_string(), &request.currency)
        .await
    {
        Ok(account) => {
            let mut response =
                json_response(StatusCode::CREATED, &WalletResponse::from(account.clone()));
            response.headers_mut().insert(
                header::LOCATION,
                header::HeaderValue::from_str(&format!("/v1/wallets/{}", account.id))
                    .expect("a wallet ID is a valid header value"),
            );
            response
        }
        Err(error) => error_response(&error, None),
    }
}

async fn get_wallet(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let id = match wallet_id(&id) {
        Ok(id) => id,
        Err(error) => return error_response(&error, None),
    };
    match api.service.as_user(caller).wallet(id).await {
        Ok(account) => json_response(StatusCode::OK, &WalletResponse::from(account)),
        Err(error) => error_response(&error, None),
    }
}

async fn get_balance(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let id = match wallet_id(&id) {
        Ok(id) => id,
        Err(error) => return error_response(&error, None),
    };
    match api.service.as_user(caller).balance(id).await {
        Ok(balance) => json_response(StatusCode::OK, &BalanceResponse::from(balance)),
        Err(error) => error_response(&error, None),
    }
}

async fn deposit(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let id = match wallet_id(&id) {
        Ok(id) => id,
        Err(error) => return error_response(&error, None),
    };
    let amount = match decode_json::<Money>(&body) {
        Ok(amount) => amount,
        Err(error) => return error_response(&error, None),
    };
    let key = match Key::from_header(
        headers
            .get(idempotency::KEY_HEADER)
            .and_then(|value| value.to_str().ok()),
        caller.to_string(),
        "POST",
        uri.path(),
        &amount,
    ) {
        Ok(key) => key,
        Err(error) => return error_response(&error, None),
    };

    let service = api.service.clone();
    let response = api
        .keys
        .run(
            &key,
            async move |transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
                let service = service.clone();
                let amount = amount.clone();
                let posted = service
                    .deposit_in(&mut *transaction, id, amount.clone())
                    .await?;
                idempotency::Response::json(
                    StatusCode::CREATED.as_u16(),
                    &DepositResponse {
                        transaction_id: posted.transaction.id,
                        wallet_id: id,
                        amount,
                        created_at: posted.transaction.created_at,
                    },
                )
            },
        )
        .await;
    into_response(response)
}

async fn transfer(
    State(api): State<Arc<Api>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let request = match decode_json::<TransferRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let key = match Key::from_header(
        headers
            .get(idempotency::KEY_HEADER)
            .and_then(|value| value.to_str().ok()),
        caller.to_string(),
        "POST",
        uri.path(),
        &request,
    ) {
        Ok(key) => key,
        Err(error) => return error_response(&error, None),
    };

    let service = api.service.clone();
    let response = api
        .keys
        .run(
            &key,
            async move |transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
                let service = service.clone();
                let request = request.clone();
                let transfer = service
                    .transfer_in(
                        &mut *transaction,
                        &request.from,
                        &request.to,
                        Money {
                            amount: request.amount,
                            currency: request.currency,
                        },
                    )
                    .await?;
                idempotency::Response::json(
                    StatusCode::CREATED.as_u16(),
                    &TransferResponse {
                        transaction_id: transfer.transaction_id,
                        from: transfer.from,
                        to: transfer.to,
                        amount: transfer.amount,
                        created_at: transfer.created_at,
                    },
                )
            },
        )
        .await;
    into_response(response)
}

async fn list_entries(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let id = match wallet_id(&id) {
        Ok(id) => id,
        Err(error) => return error_response(&error, None),
    };
    let limit = match query_int(
        query.get("limit").map(String::as_str),
        "limit",
        DEFAULT_PAGE_SIZE,
    ) {
        Ok(limit) => limit,
        Err(error) => return error_response(&error, None),
    };
    let cursor = query.get("cursor").map(String::as_str).unwrap_or("");
    match api.service.as_user(caller).entries(id, cursor, limit).await {
        Ok(page) => {
            let entries = page
                .entries
                .into_iter()
                .map(|entry| EntryResponse {
                    id: entry.id,
                    transaction_id: entry.transaction_id,
                    direction: entry.direction,
                    amount: Money {
                        amount: entry.amount,
                        currency: entry.currency,
                    },
                    created_at: entry.created_at,
                })
                .collect();
            json_response(
                StatusCode::OK,
                &EntriesResponse {
                    entries,
                    next_cursor: page.next_cursor,
                },
            )
        }
        Err(error) => error_response(&error, None),
    }
}

async fn quote(State(api): State<Arc<Api>>, headers: HeaderMap, body: Bytes) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let request = match decode_json::<QuoteRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    match api.service.quote(caller, request).await {
        Ok(quote) => json_response(StatusCode::CREATED, &QuoteResponse::from(quote)),
        Err(error) => error_response(&error, None),
    }
}

async fn convert(
    State(api): State<Arc<Api>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let request = match decode_json::<ConvertRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let key = match Key::from_header(
        headers
            .get(idempotency::KEY_HEADER)
            .and_then(|value| value.to_str().ok()),
        caller.to_string(),
        "POST",
        uri.path(),
        &request,
    ) {
        Ok(key) => key,
        Err(error) => return error_response(&error, None),
    };

    let service = api.service.clone();
    let response = api
        .keys
        .run(
            &key,
            async move |transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>| {
                let service = service.clone();
                let used = service
                    .convert_in(&mut *transaction, caller, request.quote_id)
                    .await?;
                idempotency::Response::json(
                    StatusCode::CREATED.as_u16(),
                    &QuoteResponse::from(used),
                )
            },
        )
        .await;
    into_response(response)
}

async fn statement(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let caller = match caller(&api, &headers) {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let id = match wallet_id(&id) {
        Ok(id) => id,
        Err(error) => return error_response(&error, None),
    };
    let (from, to) = match period(&query) {
        Ok(period) => period,
        Err(error) => return error_response(&error, None),
    };
    let lines = match api
        .service
        .as_user(caller)
        .statement(id, midnight(from), midnight(to))
        .await
    {
        Ok(lines) => lines,
        Err(error) => return error_response(&error, None),
    };

    let mut records = vec![
        STATEMENT_HEADER
            .iter()
            .map(|field| (*field).to_owned())
            .collect::<Vec<_>>(),
    ];
    for line in lines {
        match line.record() {
            Ok(record) => records.push(record),
            Err(error) => return error_response(&error, None),
        }
    }
    csv_response(records, &format!("statement-{from}-to-{to}.csv"))
}

async fn trial_balance(
    State(api): State<Arc<Api>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let mut validation = Validation::new();
    let day = match query.get("date").map(String::as_str) {
        Some(value) => match parse_date(value) {
            Some(date) => date,
            None => {
                validation.add("date", "must be a date, like 2026-11-30");
                return error_response(&validation.finish().expect("a recorded field"), None);
            }
        },
        None => {
            validation.add("date", "must be a date, like 2026-11-30");
            return error_response(&validation.finish().expect("a recorded field"), None);
        }
    };

    let before = midnight(day) + chrono::Duration::days(1);
    let rows = match api.service.trial_balance(before).await {
        Ok(rows) => rows,
        Err(error) => return error_response(&error, None),
    };
    let mut records = vec![
        ["currency", "account", "debits", "credits", "balance"]
            .iter()
            .map(|field| (*field).to_owned())
            .collect::<Vec<_>>(),
    ];
    for row in rows {
        let mut record = vec![row.currency.clone(), row.account.clone()];
        for amount in [row.debits, row.credits, row.debits - row.credits] {
            match formatted(amount, &row.currency) {
                Ok(value) => record.push(value),
                Err(error) => return error_response(&error, None),
            }
        }
        records.push(record);
    }
    csv_response(records, &format!("trial-balance-{day}.csv"))
}

fn into_response(result: Result<idempotency::Response, AppError>) -> Response {
    match result {
        Ok(response) => response.into_http(),
        Err(error) => error_response(&error, None),
    }
}

fn period(query: &HashMap<String, String>) -> Result<(NaiveDate, NaiveDate), AppError> {
    let mut validation = Validation::new();
    let from = match query.get("from").map(String::as_str) {
        Some(value) => parse_date(value).or_else(|| {
            validation.add("from", "must be a date, like 2026-11-30");
            None
        }),
        None => {
            validation.add("from", "must be a date, like 2026-11-30");
            None
        }
    };
    let to = match query.get("to").map(String::as_str) {
        Some(value) => parse_date(value).or_else(|| {
            validation.add("to", "must be a date, like 2026-11-30");
            None
        }),
        None => {
            validation.add("to", "must be a date, like 2026-11-30");
            None
        }
    };
    let (Some(from), Some(to)) = (from, to) else {
        return Err(validation.finish().expect("a recorded field"));
    };
    let limit = from.checked_add_months(Months::new(12));
    if to < from || limit.is_none_or(|limit| to > limit) {
        validation.add("to", "must be on or after from, and at most a year later");
        return Err(validation.finish().expect("a recorded field"));
    }
    Ok((from, to))
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

fn midnight(date: NaiveDate) -> DateTime<Utc> {
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight is a valid time"))
}

fn formatted(amount: i64, currency: &str) -> Result<String, AppError> {
    let currency = Currency::try_from(currency)
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
    fx_format(FxMoney::new(amount, currency))
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))
}

fn csv_response(records: Vec<Vec<String>>, filename: &str) -> Response {
    let mut body = String::new();
    for record in records {
        body.push_str(
            &record
                .iter()
                .map(|field| csv_field(field))
                .collect::<Vec<_>>()
                .join(","),
        );
        body.push('\n');
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            header::HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
                .expect("a date-based filename is a valid header"),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .expect("a valid response")
}

fn csv_field(field: &str) -> String {
    let needs_quotes = field.contains([',', '"', '\r', '\n'])
        || field
            .chars()
            .next()
            .is_some_and(|first| first == ' ' || first == '\t');
    if needs_quotes {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}
