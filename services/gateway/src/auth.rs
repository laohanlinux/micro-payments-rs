//! The auth's routes over rust-micro gRPC. This only translates protobuf to
//! the public JSON.

use std::{sync::Arc, time::Duration};

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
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
        request_context,
    },
    proto::generated::{auth::v1 as pb, services::AuthServiceClient},
};

const AUTH_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct AuthAPI {
    client: Option<AuthServiceClient>,
}

impl AuthAPI {
    pub fn new(client: Option<AuthServiceClient>) -> Self {
        Self { client }
    }

    fn client(&self) -> Result<&AuthServiceClient, AppError> {
        self.client.as_ref().ok_or_else(|| {
            AppError::internal(std::io::Error::other("auth client is not configured"))
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    email: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshRequest {
    refresh_token: String,
}

#[derive(Serialize)]
struct UserResponse {
    id: String,
    email: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct TokenResponse {
    access_token: String,
    token_type: &'static str,
    expires_in: i64,
    refresh_token: String,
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
    ctx.set_deadline(AUTH_DEADLINE);
    ctx
}

fn to_timestamp(value: Option<Timestamp>) -> DateTime<Utc> {
    value
        .and_then(|time| {
            DateTime::from_timestamp(time.seconds, u32::try_from(time.nanos).unwrap_or(0))
        })
        .unwrap_or_default()
}

fn to_user(user: Option<pb::User>) -> UserResponse {
    match user {
        Some(user) => UserResponse {
            id: user.id,
            email: user.email,
            created_at: to_timestamp(user.created_at),
        },
        None => UserResponse {
            id: String::new(),
            email: String::new(),
            created_at: DateTime::default(),
        },
    }
}

fn token_response(tokens: Option<pb::Tokens>) -> Response {
    let tokens = tokens.unwrap_or_default();
    let mut response = json_response(
        StatusCode::OK,
        &TokenResponse {
            access_token: tokens.access_token,
            token_type: "Bearer",
            expires_in: tokens.expires_in,
            refresh_token: tokens.refresh_token,
        },
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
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
            header::HeaderValue::from_static(challenge),
        );
    }
    response
}

pub async fn register(
    State(api): State<Arc<AuthAPI>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let credentials = match decode_json::<Credentials>(&body) {
        Ok(credentials) => credentials,
        Err(error) => return error_response(&error, None),
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    match client
        .register(
            &call_context(&headers),
            &pb::RegisterRequest {
                email: credentials.email,
                password: credentials.password,
            },
        )
        .await
    {
        Ok(response) => json_response(StatusCode::CREATED, &to_user(response.user)),
        Err(error) => error_response(&from_rpc(error), None),
    }
}

pub async fn login(State(api): State<Arc<AuthAPI>>, headers: HeaderMap, body: Bytes) -> Response {
    let credentials = match decode_json::<Credentials>(&body) {
        Ok(credentials) => credentials,
        Err(error) => return error_response(&error, None),
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    match client
        .login(
            &call_context(&headers),
            &pb::LoginRequest {
                email: credentials.email,
                password: credentials.password,
            },
        )
        .await
    {
        Ok(response) => token_response(response.tokens),
        Err(error) => error_response(&from_rpc(error), None),
    }
}

pub async fn refresh(State(api): State<Arc<AuthAPI>>, headers: HeaderMap, body: Bytes) -> Response {
    let request = match decode_json::<RefreshRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    match client
        .refresh(
            &call_context(&headers),
            &pb::RefreshRequest {
                refresh_token: request.refresh_token,
            },
        )
        .await
    {
        Ok(response) => token_response(response.tokens),
        Err(error) => error_response(&from_rpc(error), None),
    }
}

pub async fn logout(State(api): State<Arc<AuthAPI>>, headers: HeaderMap, body: Bytes) -> Response {
    let request = match decode_json::<RefreshRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    match client
        .logout(
            &call_context(&headers),
            &pb::LogoutRequest {
                refresh_token: request.refresh_token,
            },
        )
        .await
    {
        Ok(_) => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(axum::body::Body::empty())
            .expect("a valid response"),
        Err(error) => error_response(&from_rpc(error), None),
    }
}

pub async fn me(State(api): State<Arc<AuthAPI>>, headers: HeaderMap) -> Response {
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    match client.me(&call_context(&headers), &pb::MeRequest {}).await {
        Ok(response) => json_response(StatusCode::OK, &to_user(response.user)),
        Err(error) => unauthorized(error),
    }
}
