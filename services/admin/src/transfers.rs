//! Transfer history endpoints for reviewers.

use std::collections::HashMap;

use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use payments_shared::{
    platform::{
        authn::Role,
        errors::Validation,
        http::{error_response, query_int},
        rpc,
    },
    proto::generated::transfer::v1 as pb,
};

use crate::{
    app::AppState,
    reviews::{ReviewListResponse, from_pb_review},
    session,
};

pub async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let session = match session::session(&state, &headers) {
        Ok(session) => session,
        Err(error) => return error_response(&error, None),
    };
    if let Err(error) = session::require_role(&session, Role::Reviewer) {
        return error_response(&error, None);
    }
    let client = match session::transfer_client(&state) {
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
            .list_transfers(
                &session::call_context(&headers, Some(&session.token)),
                &pb::ListTransfersRequest {
                    cursor: query.get("cursor").cloned().unwrap_or_default(),
                    limit,
                    state: query.get("state").cloned().unwrap_or_default(),
                    user_id: query.get("user_id").cloned().unwrap_or_default(),
                },
            )
            .await,
    ) {
        Ok(response) => response,
        Err(error) => return error_response(&error, None),
    };
    let transfers = match response
        .transfers
        .into_iter()
        .map(from_pb_review)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(transfers) => transfers,
        Err(error) => return error_response(&error, None),
    };
    session::json_no_store(
        StatusCode::OK,
        &ReviewListResponse {
            transfers,
            next_cursor: response.next_cursor,
        },
    )
}
