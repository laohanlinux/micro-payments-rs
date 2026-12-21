//! Errors the gateway answers with itself, and the HTTP presentation of
//! upstream RPC errors.

use axum::{
    http::{HeaderValue, header},
    response::Response,
};
use payments_shared::platform::{errors::AppError, http::error_response};

pub fn rate_limited() -> AppError {
    AppError::request(
        "rate_limited",
        "too many requests, try again after Retry-After seconds",
    )
}

pub fn upstream_timeout() -> AppError {
    AppError::request("upstream_timeout", "the service took too long to answer")
}

pub fn rpc_error(error: AppError) -> Response {
    let mut response = error_response(&error, None);
    if error.status() == 401 {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer error=\"invalid_token\""),
        );
    }
    response
}
