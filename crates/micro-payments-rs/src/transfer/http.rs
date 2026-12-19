//! The transfer HTTP API: asynchronous, with a review API for our risk team.

use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    db::transfer::CreateTransferParams,
    platform::{
        authn::{self, Verifier},
        errors::{AppError, Validation},
        http::{decode_json, error_response, json_response},
        idempotency,
    },
    transfer::{
        model::{Transfer, Verdict, rejection_reason, transfer_not_found},
        store::Store,
        wallet::WalletInfo,
    },
};

/// The most one transfer can move, in minor units: the wallet's limit, a
/// million dollars.
pub const MAX_AMOUNT: i64 = 100_000_000;

struct Api {
    store: Store,
    wallet: Option<Arc<dyn WalletInfo>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    verifier: Arc<Verifier>,
}

pub struct Handler {
    store: Store,
    wallet: Option<Arc<dyn WalletInfo>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    verifier: Verifier,
}

impl Handler {
    pub fn new(store: Store, wake: Arc<dyn Fn() + Send + Sync>, verifier: Verifier) -> Self {
        Self {
            store,
            wallet: None,
            wake,
            verifier,
        }
    }

    /// Makes the handler preflight wallets before creating a transfer.
    pub fn with_wallet(mut self, wallet: Arc<dyn WalletInfo>) -> Self {
        self.wallet = Some(wallet);
        self
    }

    pub fn router(self) -> Router {
        let api = Arc::new(Api {
            store: self.store,
            wallet: self.wallet,
            wake: self.wake,
            verifier: Arc::new(self.verifier),
        });
        let public = Router::new()
            .route("/v1/transfers", post(create))
            .route("/v1/transfers/{id}", get(get_transfer))
            .with_state(api.clone());
        let internal = Router::new()
            .route("/internal/transfers/{id}/approve", post(approve))
            .route("/internal/transfers/{id}/reject", post(reject))
            .with_state(api);
        public.merge(crate::platform::mtls::allow_router(internal, &["ops"]))
    }
}

fn caller(api: &Api, headers: &HeaderMap) -> Result<authn::User, Response> {
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let token = authn::bearer(value);
    if token.is_empty() {
        return Err(unauthorized(&authn::missing_token(), "Bearer"));
    }
    match api.verifier.verify(token) {
        Ok(user) => Ok(user),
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

fn require_role(user: &authn::User, role: &str) -> Result<(), Response> {
    if user.roles.iter().any(|held| held == role) {
        Ok(())
    } else {
        Err(error_response(
            &AppError::forbidden().detail(format!("only a {role} may do this")),
            None,
        ))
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewRequest {
    note: String,
}

fn valid_currency(currency: &str) -> bool {
    currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_uppercase())
}

async fn create(State(api): State<Arc<Api>>, headers: HeaderMap, body: Bytes) -> Response {
    let user = match caller(&api, &headers) {
        Ok(user) => user,
        Err(response) => return response,
    };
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

    let mut validation = Validation::new();
    let from = Uuid::parse_str(&request.from).ok();
    if from.is_none() {
        validation.add("from", "must be a wallet ID");
    }
    let to = Uuid::parse_str(&request.to).ok();
    if to.is_none() {
        validation.add("to", "must be a wallet ID");
    } else if to == from {
        validation.add("to", "must be a different wallet");
    }
    if request.amount <= 0 {
        validation.add(
            "amount",
            "must be a positive number of minor units, like 1050 for 10.50",
        );
    } else if request.amount > MAX_AMOUNT {
        validation.add("amount", format!("must be at most {MAX_AMOUNT}"));
    }
    if !valid_currency(&request.currency) {
        validation.add("currency", "must be a three-letter ISO 4217 code, like USD");
    }
    if let Some(error) = validation.finish() {
        return error_response(&error, None);
    }
    let (Some(from), Some(to)) = (from, to) else {
        unreachable!("validation would have refused a missing wallet ID");
    };

    match api.store.get_by_key(user.id, &key).await {
        Ok(Some(existing)) => {
            if existing.from != from
                || existing.to != to
                || existing.amount != request.amount
                || existing.currency != request.currency
            {
                return error_response(&idempotency::key_reused(), None);
            }
            return accepted(&existing, true);
        }
        Ok(None) => {}
        Err(error) => return error_response(&error, None),
    }

    if let Some(wallet) = &api.wallet {
        let mut validation = Validation::new();
        if let Err(error) = validate_wallets(
            wallet.as_ref(),
            user.id,
            from,
            to,
            &request.currency,
            &mut validation,
        )
        .await
        {
            return error_response(&error, None);
        }
        if let Some(error) = validation.finish() {
            return error_response(&error, None);
        }
    }

    let created = api
        .store
        .create(CreateTransferParams {
            user_id: user.id,
            idempotency_key: key,
            from_wallet_id: from,
            to_wallet_id: to,
            amount: request.amount,
            currency: request.currency.clone(),
            trace_context: crate::platform::request_context::trace_carrier(),
        })
        .await;
    let (transfer, created) = match created {
        Ok(result) => result,
        Err(error) => return error_response(&error, None),
    };
    if !created
        && (transfer.from != from
            || transfer.to != to
            || transfer.amount != request.amount
            || transfer.currency != request.currency)
    {
        return error_response(&idempotency::key_reused(), None);
    }
    let response = accepted(&transfer, !created);
    if created {
        (api.wake)();
    }
    response
}

/// Rejects wallets that cannot participate in the transfer: missing, frozen,
/// in another currency, or not owned by the caller.
async fn validate_wallets(
    wallet: &dyn WalletInfo,
    user: Uuid,
    from: Uuid,
    to: Uuid,
    currency: &str,
    validation: &mut Validation,
) -> Result<(), AppError> {
    match wallet.describe_wallet(from).await {
        Ok(details) => {
            if details.owner_id != user {
                validation.add("from", "no such wallet");
            } else if details.currency != currency {
                validation.add(
                    "currency",
                    format!(
                        "must match the from wallet's currency, {}",
                        details.currency
                    ),
                );
            } else if details.frozen {
                validation.add("from", "wallet is frozen");
            }
        }
        Err(error) if rejection_reason(&error) == Some("wallet_not_found") => {
            validation.add("from", "no such wallet");
        }
        Err(error) => return Err(error.context("describe from wallet")),
    }

    match wallet.describe_wallet(to).await {
        Ok(details) => {
            if details.currency != currency {
                validation.add("to", format!("must be a {currency} wallet"));
            } else if details.frozen {
                validation.add("to", "wallet is frozen");
            }
        }
        Err(error) if rejection_reason(&error) == Some("wallet_not_found") => {
            validation.add("to", "no such wallet");
        }
        Err(error) => return Err(error.context("describe to wallet")),
    }
    Ok(())
}

fn accepted(transfer: &Transfer, replayed: bool) -> Response {
    let mut response = json_response(StatusCode::ACCEPTED, transfer);
    let headers = response.headers_mut();
    headers.insert(
        header::LOCATION,
        header::HeaderValue::from_str(&format!("/v1/transfers/{}", transfer.id))
            .expect("a transfer ID is a valid header value"),
    );
    if replayed {
        headers.insert(
            idempotency::REPLAYED_HEADER,
            header::HeaderValue::from_static("true"),
        );
    }
    response
}

async fn get_transfer(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let user = match caller(&api, &headers) {
        Ok(user) => user,
        Err(response) => return response,
    };
    let Ok(id) = Uuid::parse_str(&id) else {
        return error_response(&transfer_not_found(), None);
    };
    match api.store.get(id).await {
        Ok(transfer) if transfer.user_id == user.id => json_response(StatusCode::OK, &transfer),
        Ok(_) => error_response(&transfer_not_found(), None),
        Err(error) => error_response(&error, None),
    }
}

async fn approve(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    review(api, headers, id, body, true).await
}

async fn reject(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    review(api, headers, id, body, false).await
}

async fn review(
    api: Arc<Api>,
    headers: HeaderMap,
    id: String,
    body: Bytes,
    approve: bool,
) -> Response {
    let user = match caller(&api, &headers) {
        Ok(user) => user,
        Err(response) => return response,
    };
    if let Err(response) = require_role(&user, "reviewer") {
        return response;
    }
    let request = match decode_json::<ReviewRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let mut validation = Validation::new();
    if request.note.is_empty() {
        validation.add("note", "is required: say why");
    }
    if let Some(error) = validation.finish() {
        return error_response(&error, None);
    }
    let Ok(id) = Uuid::parse_str(&id) else {
        return error_response(&transfer_not_found(), None);
    };
    let transfer = match api.store.get(id).await {
        Ok(transfer) => transfer,
        Err(error) => return error_response(&error, None),
    };
    match api
        .store
        .review(
            &transfer,
            Verdict {
                approve,
                reviewer: user.id.to_string(),
                note: request.note,
            },
        )
        .await
    {
        Ok(moved) => {
            (api.wake)();
            json_response(StatusCode::OK, &moved)
        }
        Err(error) => error_response(&error, None),
    }
}
