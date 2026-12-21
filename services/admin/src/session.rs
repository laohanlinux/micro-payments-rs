//! Browser session endpoints and HTTP auth guards.

use std::{net::SocketAddr, time::Duration};

use chrono::{DateTime, Utc};
use payments_shared::proto::generated::services::TransferServiceClient;

use axum::{
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use base64::Engine as _;
use payments_shared::{
    platform::{
        authn::{Role, User, Verifier},
        errors::AppError,
        http::{decode_json, error_response, json_response},
        request_context, rpc,
    },
    proto::generated::{auth::v1 as pb, services::AuthServiceClient},
};
use serde::{Deserialize, Serialize};

use crate::{app::AppState, cookies, middleware};

const CALL_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Serialize)]
struct SessionResponse {
    user: UserJson,
}

#[derive(Serialize)]
struct UserJson {
    id: String,
    email: String,
    roles: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    email: String,
    password: String,
}

#[derive(Clone)]
pub(crate) struct Session {
    pub user: User,
    pub token: String,
}

pub(crate) fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

pub(crate) fn require_origin(state: &AppState, headers: &HeaderMap) -> Result<(), AppError> {
    let origin = header_value(headers, header::ORIGIN.as_str()).unwrap_or_default();
    if origin == state.config.public_origin {
        Ok(())
    } else {
        Err(AppError::forbidden().detail("origin is not allowed"))
    }
}

pub(crate) fn require_csrf(state: &AppState, headers: &HeaderMap) -> Result<(), AppError> {
    require_origin(state, headers)?;
    let cookie = cookies::get(headers, cookies::CSRF_COOKIE)
        .ok_or_else(|| AppError::forbidden().detail("missing csrf token"))?;
    let sent = header_value(headers, cookies::CSRF_HEADER).unwrap_or_default();
    if !sent.is_empty() && sent == cookie {
        Ok(())
    } else {
        Err(AppError::forbidden().detail("invalid csrf token"))
    }
}

pub(crate) fn session(state: &AppState, headers: &HeaderMap) -> Result<Session, AppError> {
    let token = cookies::get(headers, cookies::ACCESS_COOKIE)
        .ok_or_else(|| AppError::unauthenticated().detail("missing bearer token"))?;
    let user = verifier(state)?.verify(&token)?;
    Ok(Session { user, token })
}

pub(crate) fn require_console(session: &Session) -> Result<(), AppError> {
    if session.user.has_role(Role::Admin) || session.user.has_role(Role::Reviewer) {
        Ok(())
    } else {
        Err(AppError::forbidden().detail("account has no admin access"))
    }
}

pub(crate) fn require_role(session: &Session, role: Role) -> Result<(), AppError> {
    if session.user.has_role(role) {
        Ok(())
    } else {
        Err(AppError::forbidden().detail(format!("only a {role} may do this")))
    }
}

pub(crate) fn verifier(state: &AppState) -> Result<&Verifier, AppError> {
    state
        .config
        .verifier
        .as_ref()
        .ok_or_else(|| AppError::internal(std::io::Error::other("auth verifier is not configured")))
}

pub(crate) fn auth_client(state: &AppState) -> Result<&AuthServiceClient, AppError> {
    state
        .config
        .auth
        .as_ref()
        .ok_or_else(|| AppError::internal(std::io::Error::other("auth client is not configured")))
}

pub(crate) fn transfer_client(state: &AppState) -> Result<&TransferServiceClient, AppError> {
    state.config.transfer.as_ref().ok_or_else(|| {
        AppError::internal(std::io::Error::other("transfer client is not configured"))
    })
}

pub(crate) fn call_context(_headers: &HeaderMap, token: Option<&str>) -> rust_micro::Context {
    let mut ctx = rust_micro::Context::new(rust_micro::util::unique_id(""));
    if let Some(token) = token {
        ctx.set_value("Authorization", format!("Bearer {token}"));
    }
    if let Some(current) = request_context::current() {
        if !current.request_id.is_empty() {
            ctx.set_value("x-request-id", current.request_id);
        }
        if let Some(trace) = current.trace {
            ctx.set_value("traceparent", trace.traceparent());
        }
    }
    ctx.set_deadline(CALL_DEADLINE);
    ctx
}

pub(crate) fn json_no_store<T: Serialize>(status: StatusCode, value: &T) -> Response {
    let mut response = json_response(status, value);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn auth_cookie_values(
    state: &AppState,
    access: &str,
    refresh: &str,
    csrf: Option<&str>,
) -> Vec<String> {
    let secure = state.config.cookie_secure;
    let mut values = vec![
        cookies::set(
            cookies::ACCESS_COOKIE,
            access,
            cookies::ACCESS_PATH,
            true,
            secure,
        ),
        cookies::set(
            cookies::REFRESH_COOKIE,
            refresh,
            cookies::REFRESH_PATH,
            true,
            secure,
        ),
    ];
    if let Some(csrf) = csrf {
        values.push(cookies::set(
            cookies::CSRF_COOKIE,
            csrf,
            cookies::CSRF_PATH,
            false,
            secure,
        ));
    }
    values
}

fn clear_cookie_values(state: &AppState) -> Vec<String> {
    let secure = state.config.cookie_secure;
    vec![
        cookies::clear(cookies::ACCESS_COOKIE, cookies::ACCESS_PATH, true, secure),
        cookies::clear(cookies::REFRESH_COOKIE, cookies::REFRESH_PATH, true, secure),
        cookies::clear(cookies::CSRF_COOKIE, cookies::CSRF_PATH, false, secure),
    ]
}

fn error_with_cleared_cookies(state: &AppState, error: &AppError) -> Response {
    let mut response = error_response(error, None);
    cookies::append(&mut response, clear_cookie_values(state));
    response
}

pub(crate) fn datetime(value: Option<prost_types::Timestamp>) -> DateTime<Utc> {
    value
        .and_then(|time| {
            DateTime::from_timestamp(time.seconds, u32::try_from(time.nanos).unwrap_or(0))
        })
        .unwrap_or_default()
}

fn new_csrf_token() -> String {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).expect("the operating system random source is unavailable");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn missing_tokens() -> AppError {
    AppError::internal(std::io::Error::other("auth response has no tokens"))
}

fn missing_user() -> AppError {
    AppError::internal(std::io::Error::other("auth response has no user"))
}

pub async fn login(State(state): State<AppState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;
    if let Err(error) = require_origin(&state, &headers) {
        return error_response(&error, None);
    }
    let ip = middleware::client_ip(
        &headers,
        parts.extensions.get::<ConnectInfo<SocketAddr>>(),
        state.config.trust_proxy,
    );
    if let Err(error) = state.limiter.check(&ip) {
        return error_response(&error, None);
    }
    let bytes = match middleware::read_body(body).await {
        Ok(bytes) => bytes,
        Err(error) => return error_response(&error, None),
    };
    let credentials: Credentials = match decode_json(&bytes) {
        Ok(credentials) => credentials,
        Err(error) => return error_response(&error, None),
    };
    let client = match auth_client(&state) {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match rpc::check(
        client
            .login(
                &call_context(&headers, None),
                &pb::LoginRequest {
                    email: credentials.email,
                    password: credentials.password,
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    let Some(tokens) = response.tokens else {
        return error_response(&missing_tokens(), None);
    };
    let verified = match verifier(&state).and_then(|verifier| verifier.verify(&tokens.access_token))
    {
        Ok(user) => user,
        Err(error) => return error_response(&error, None),
    };
    if !verified.has_role(Role::Admin) && !verified.has_role(Role::Reviewer) {
        if let Err(error) = rpc::check(
            client
                .logout(
                    &call_context(&headers, None),
                    &pb::LogoutRequest {
                        refresh_token: tokens.refresh_token.clone(),
                    },
                )
                .await,
        ) {
            tracing::warn!(%error, "could not revoke a non-admin login");
        }
        return error_response(
            &AppError::forbidden().detail("account has no admin access"),
            None,
        );
    }
    let me = match rpc::check(
        client
            .me(
                &call_context(&headers, Some(&tokens.access_token)),
                &pb::MeRequest {},
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    let Some(user) = me.user else {
        return error_response(&missing_user(), None);
    };
    let csrf = new_csrf_token();
    let response = json_no_store(
        StatusCode::OK,
        &SessionResponse {
            user: UserJson {
                id: verified.id.to_string(),
                email: user.email,
                roles: verified.roles,
            },
        },
    );
    let mut response = response;
    cookies::append(
        &mut response,
        auth_cookie_values(
            &state,
            &tokens.access_token,
            &tokens.refresh_token,
            Some(&csrf),
        ),
    );
    response
}

pub async fn current(State(state): State<AppState>, request: Request) -> Response {
    let headers = request.headers();
    let session = match session(&state, headers) {
        Ok(session) => session,
        Err(error) => return error_response(&error, None),
    };
    if let Err(error) = require_console(&session) {
        return error_response(&error, None);
    }
    let client = match auth_client(&state) {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let me = match rpc::check(
        client
            .me(
                &call_context(headers, Some(&session.token)),
                &pb::MeRequest {},
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    let Some(user) = me.user else {
        return error_response(&missing_user(), None);
    };
    json_no_store(
        StatusCode::OK,
        &SessionResponse {
            user: UserJson {
                id: session.user.id.to_string(),
                email: user.email,
                roles: session.user.roles,
            },
        },
    )
}

pub async fn refresh(State(state): State<AppState>, request: Request) -> Response {
    let (parts, _body) = request.into_parts();
    let headers = parts.headers;
    if let Err(error) = require_csrf(&state, &headers) {
        return error_response(&error, None);
    }
    let Some(refresh_token) = cookies::get(&headers, cookies::REFRESH_COOKIE) else {
        return error_with_cleared_cookies(
            &state,
            &AppError::unauthenticated().detail("missing refresh token"),
        );
    };
    let client = match auth_client(&state) {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match rpc::check(
        client
            .refresh(
                &call_context(&headers, None),
                &pb::RefreshRequest { refresh_token },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => {
            if error.status() == 401 {
                return error_with_cleared_cookies(&state, &error);
            }
            return error_response(&error, None);
        }
    };
    let Some(tokens) = response.tokens else {
        return error_response(&missing_tokens(), None);
    };
    let verified = match verifier(&state).and_then(|verifier| verifier.verify(&tokens.access_token))
    {
        Ok(user) => user,
        Err(error) => return error_with_cleared_cookies(&state, &error),
    };
    if !verified.has_role(Role::Admin) && !verified.has_role(Role::Reviewer) {
        let _ = client
            .logout(
                &call_context(&headers, None),
                &pb::LogoutRequest {
                    refresh_token: tokens.refresh_token.clone(),
                },
            )
            .await;
        return error_with_cleared_cookies(
            &state,
            &AppError::forbidden().detail("account has no admin access"),
        );
    }
    let me = match rpc::check(
        client
            .me(
                &call_context(&headers, Some(&tokens.access_token)),
                &pb::MeRequest {},
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    let Some(user) = me.user else {
        return error_response(&missing_user(), None);
    };
    let response = json_no_store(
        StatusCode::OK,
        &SessionResponse {
            user: UserJson {
                id: verified.id.to_string(),
                email: user.email,
                roles: verified.roles,
            },
        },
    );
    let mut response = response;
    cookies::append(
        &mut response,
        auth_cookie_values(&state, &tokens.access_token, &tokens.refresh_token, None),
    );
    response
}

pub async fn logout(State(state): State<AppState>, request: Request) -> Response {
    let (parts, _body) = request.into_parts();
    let headers = parts.headers;
    if let Err(error) = require_csrf(&state, &headers) {
        return error_response(&error, None);
    }
    if let Some(refresh_token) = cookies::get(&headers, cookies::REFRESH_COOKIE)
        && let Ok(client) = auth_client(&state)
        && let Err(error) = rpc::check(
            client
                .logout(
                    &call_context(&headers, None),
                    &pb::LogoutRequest { refresh_token },
                )
                .await,
        )
    {
        tracing::warn!(%error, "auth logout failed; clearing local session");
    }
    let mut response = Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .expect("a valid empty response");
    cookies::append(&mut response, clear_cookie_values(&state));
    response
}
