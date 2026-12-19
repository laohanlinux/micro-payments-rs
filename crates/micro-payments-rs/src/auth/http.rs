//! The auth service's HTTP API.

use std::sync::Arc;

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    auth::service::{Service, Tokens, User, user_not_found},
    platform::{
        authn::{self, Verifier},
        http::{decode_json, error_response, json_response},
    },
};

struct Api {
    service: Service,
    verifier: Verifier,
}

pub fn router(service: Service, verifier: Verifier) -> Router {
    let api = Arc::new(Api { service, verifier });
    let public = Router::new()
        .route("/v1/auth/register", post(register))
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/refresh", post(refresh))
        .route("/v1/auth/logout", post(logout))
        .route("/v1/auth/me", get(me))
        .with_state(api.clone());
    let internal = Router::new()
        .route("/internal/users/{id}", get(user))
        .with_state(api);
    public.merge(crate::platform::mtls::allow_router(
        internal,
        &["notification"],
    ))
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
    id: Uuid,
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

impl From<User> for UserResponse {
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            email: user.email,
            created_at: user.created_at,
        }
    }
}

async fn register(State(api): State<Arc<Api>>, body: Bytes) -> Response {
    let credentials = match decode_json::<Credentials>(&body) {
        Ok(credentials) => credentials,
        Err(error) => return error_response(&error, None),
    };
    match api
        .service
        .register(&credentials.email, &credentials.password)
        .await
    {
        Ok(user) => json_response(StatusCode::CREATED, &UserResponse::from(user)),
        Err(error) => error_response(&error, None),
    }
}

async fn login(State(api): State<Arc<Api>>, body: Bytes) -> Response {
    let credentials = match decode_json::<Credentials>(&body) {
        Ok(credentials) => credentials,
        Err(error) => return error_response(&error, None),
    };
    match api
        .service
        .login(&credentials.email, &credentials.password)
        .await
    {
        Ok(tokens) => token_response(&tokens),
        Err(error) => error_response(&error, None),
    }
}

async fn refresh(State(api): State<Arc<Api>>, body: Bytes) -> Response {
    let request = match decode_json::<RefreshRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    match api.service.refresh(&request.refresh_token).await {
        Ok(tokens) => token_response(&tokens),
        Err(error) => error_response(&error, None),
    }
}

async fn logout(State(api): State<Arc<Api>>, body: Bytes) -> Response {
    let request = match decode_json::<RefreshRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    match api.service.logout(&request.refresh_token).await {
        Ok(()) => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .expect("a valid response"),
        Err(error) => error_response(&error, None),
    }
}

async fn me(State(api): State<Arc<Api>>, headers: HeaderMap) -> Response {
    let id = match authorize(&api, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    match api.service.user(id).await {
        Ok(user) => json_response(StatusCode::OK, &UserResponse::from(user)),
        Err(error) => error_response(&error, None),
    }
}

async fn user(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    let Ok(id) = Uuid::parse_str(&id) else {
        return error_response(&user_not_found(), None);
    };
    match api.service.user(id).await {
        Ok(user) => json_response(StatusCode::OK, &UserResponse::from(user)),
        Err(error) => error_response(&error, None),
    }
}

fn token_response(tokens: &Tokens) -> Response {
    let mut response = json_response(
        StatusCode::OK,
        &TokenResponse {
            access_token: tokens.access.clone(),
            token_type: "Bearer",
            expires_in: tokens.expires_in.as_secs() as i64,
            refresh_token: tokens.refresh.clone(),
        },
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn authorize(api: &Api, headers: &HeaderMap) -> Result<Uuid, Response> {
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let token = authn::bearer(value);
    if token.is_empty() {
        let mut response = error_response(&authn::missing_token(), None);
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer"),
        );
        return Err(response);
    }

    match api.verifier.verify(token) {
        Ok(user) => Ok(user.id),
        Err(error) => {
            let mut response = error_response(&error, None);
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Bearer error=\"invalid_token\""),
            );
            Err(response)
        }
    }
}
