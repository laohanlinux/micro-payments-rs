//! Maps rust-micro errors from the upstream services to admin HTTP responses.

use payments_shared::platform::errors::AppError;

/// Turns a rust-micro service error into the HTTP error a browser sees.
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
        409 => AppError::request(409, "conflict", error.detail),
        422 => {
            if let Some(fields) = error.detail.strip_prefix("invalid input: ") {
                let fields = fields
                    .split(',')
                    .map(|field| (field.trim().to_owned(), "is invalid".to_owned()))
                    .collect();
                AppError::validation(fields)
            } else {
                AppError::request(422, "failed_precondition", error.detail)
            }
        }
        502 | 503 => AppError::request(
            502,
            "upstream_unavailable",
            "a service is unavailable, try again later",
        ),
        504 => AppError::request(504, "upstream_timeout", "a service took too long to answer"),
        _ => AppError::internal(std::io::Error::other(error.detail)),
    }
}
