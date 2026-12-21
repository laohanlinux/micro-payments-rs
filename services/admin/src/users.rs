//! User listing and role management endpoints.

use std::collections::HashMap;

use axum::{
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{DateTime, Utc};
use payments_shared::{
    platform::{
        authn::Role,
        errors::{AppError, Validation},
        http::{decode_json, error_response, query_int},
        rpc,
    },
    proto::generated::auth::v1 as pb,
};
use serde::{Deserialize, Serialize};

use crate::{app::AppState, middleware, session};

#[derive(Serialize)]
struct UserListResponse {
    users: Vec<AdminUserJson>,
    next_cursor: String,
}

#[derive(Serialize)]
struct UserResponse {
    user: AdminUserJson,
}

#[derive(Serialize)]
struct AdminUserJson {
    id: String,
    email: String,
    roles: Vec<String>,
    created_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RolesBody {
    roles: Vec<String>,
}

fn from_pb_user(user: pb::AdminUser) -> AdminUserJson {
    AdminUserJson {
        id: user.id,
        email: user.email,
        roles: user.roles,
        created_at: session::datetime(user.created_at),
    }
}

pub async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match session::session(&state, &headers) {
        Ok(session) => session,
        Err(error) => return error_response(&error, None),
    };
    if let Err(error) = session::require_role(&session, Role::Admin) {
        return error_response(&error, None);
    }
    let client = match session::auth_client(&state) {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let limit = match query_int(query.get("limit").map(String::as_str), "limit", 0) {
        Ok(limit) => limit,
        Err(error) => return error_response(&error, None),
    };
    let Ok(limit) = i32::try_from(limit) else {
        let mut validation = Validation::new();
        validation.add("limit", "must be between 1 and 100");
        return error_response(&validation.finish().expect("a recorded field"), None);
    };
    let response = match rpc::check(
        client
            .list_users(
                &session::call_context(&headers, Some(&session.token)),
                &pb::ListUsersRequest {
                    query: query.get("query").cloned().unwrap_or_default(),
                    cursor: query.get("cursor").cloned().unwrap_or_default(),
                    limit,
                    role: query.get("role").cloned().unwrap_or_default(),
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    session::json_no_store(
        StatusCode::OK,
        &UserListResponse {
            users: response.users.into_iter().map(from_pb_user).collect(),
            next_cursor: response.next_cursor,
        },
    )
}

pub async fn set_roles(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;
    if let Err(error) = session::require_csrf(&state, &headers) {
        return error_response(&error, None);
    }
    let session = match session::session(&state, &headers) {
        Ok(session) => session,
        Err(error) => return error_response(&error, None),
    };
    if let Err(error) = session::require_role(&session, Role::Admin) {
        return error_response(&error, None);
    }
    let bytes = match middleware::read_body(body).await {
        Ok(bytes) => bytes,
        Err(error) => return error_response(&error, None),
    };
    let payload: RolesBody = match decode_json(&bytes) {
        Ok(payload) => payload,
        Err(error) => return error_response(&error, None),
    };
    let client = match session::auth_client(&state) {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match rpc::check(
        client
            .set_user_roles(
                &session::call_context(&headers, Some(&session.token)),
                &pb::SetUserRolesRequest {
                    user_id: id,
                    roles: payload.roles,
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    let Some(user) = response.user else {
        return error_response(
            &AppError::internal(std::io::Error::other("set roles response has no user")),
            None,
        );
    };
    session::json_no_store(
        StatusCode::OK,
        &UserResponse {
            user: from_pb_user(user),
        },
    )
}
