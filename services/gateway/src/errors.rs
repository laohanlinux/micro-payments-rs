//! Errors the gateway answers with itself, and the mapping from service
//! errors to HTTP.

use micro_payments_rs::platform::errors::AppError;

pub fn rate_limited() -> AppError {
    AppError::request(
        429,
        "rate_limited",
        "too many requests, try again after Retry-After seconds",
    )
}

pub fn upstream_timeout() -> AppError {
    AppError::request(
        504,
        "upstream_timeout",
        "the service took too long to answer",
    )
}

pub fn upstream_unavailable() -> AppError {
    AppError::request(
        502,
        "upstream_unavailable",
        "the service is unavailable, try again later",
    )
}

/// Turns a rust-micro service error into the HTTP error a client sees.
pub fn from_rpc(error: rust_micro::Error) -> AppError {
    match error.code {
        400 => {
            let code = if error.detail.contains("Idempotency-Key") {
                "idempotency_key_required"
            } else {
                "bad_request"
            };
            AppError::request(400, code, error.detail)
        }
        401 => AppError::request(401, "unauthenticated", error.detail),
        403 => AppError::request(403, "forbidden", error.detail),
        404 => AppError::request(404, "not_found", error.detail),
        409 => {
            let code = if error.detail.contains("still in progress") {
                "request_in_progress"
            } else {
                "conflict"
            };
            AppError::request(409, code, error.detail)
        }
        422 => {
            if let Some(fields) = error.detail.strip_prefix("invalid input: ") {
                let fields = fields
                    .split(',')
                    .map(|field| (field.trim().to_owned(), "is invalid".to_owned()))
                    .collect();
                AppError::validation(fields)
            } else {
                let code = rule_code(&error.detail);
                AppError::request(422, code, error.detail)
            }
        }
        502 | 503 => upstream_unavailable(),
        504 => upstream_timeout(),
        _ => AppError::internal(std::io::Error::other(error.detail)),
    }
}

fn rule_code(detail: &str) -> &'static str {
    if detail.contains("insufficient funds") {
        "insufficient_funds"
    } else if detail.contains("wallet is frozen") {
        "wallet_frozen"
    } else if detail.contains("hold was already captured or released") {
        "hold_settled"
    } else if detail.contains("wallets have different currencies") {
        "currency_mismatch"
    } else if detail.contains("open a wallet in that currency first") {
        "wallet_required"
    } else if detail.contains("quote expired") {
        "quote_expired"
    } else if detail.contains("quote was already used") {
        "quote_used"
    } else if detail.contains("Idempotency-Key") {
        "idempotency_key_reused"
    } else {
        "failed_precondition"
    }
}
