//! The webhook HTTP API: endpoints, deliveries, and replays.

use std::{collections::HashMap, sync::Arc};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::{delete, get, post},
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    db::webhook::{
        CreateEndpointParams, DeleteEndpointParams, ListDeliveriesParams, Queries, ReplayParams,
    },
    events::transfer as transfer_events,
    platform::{
        authn::{self, Verifier},
        errors::{AppError, Validation},
        http::{decode_json, error_response, json_response},
    },
    webhook::{client::check_url, signature},
};

/// The events an endpoint can subscribe to.
pub const EVENT_TYPES: [&str; 3] = [
    transfer_events::COMPLETED,
    transfer_events::FAILED,
    transfer_events::REVIEW_REQUIRED,
];

pub fn endpoint_not_found() -> AppError {
    AppError::not_found_message("webhook endpoint not found")
}

pub fn delivery_not_found() -> AppError {
    AppError::not_found_message("webhook delivery not found")
}

struct Api {
    q: Queries,
    production: bool,
    wake: Arc<dyn Fn() + Send + Sync>,
    verifier: Arc<Verifier>,
}

/// Lets users manage their endpoints, and read and replay their deliveries.
pub struct API {
    q: Queries,
    production: bool,
    wake: Arc<dyn Fn() + Send + Sync>,
    verifier: Verifier,
}

impl API {
    pub fn new(
        q: Queries,
        production: bool,
        wake: Arc<dyn Fn() + Send + Sync>,
        verifier: Verifier,
    ) -> Self {
        Self {
            q,
            production,
            wake,
            verifier,
        }
    }

    pub fn router(self) -> Router {
        let api = Arc::new(Api {
            q: self.q,
            production: self.production,
            wake: self.wake,
            verifier: Arc::new(self.verifier),
        });
        Router::new()
            .route("/v1/webhooks/endpoints", post(create).get(list))
            .route("/v1/webhooks/endpoints/{id}", delete(delete_endpoint))
            .route("/v1/webhooks/deliveries", get(deliveries))
            .route("/v1/webhooks/deliveries/{id}/replay", post(replay))
            .with_state(api)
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRequest {
    url: String,
    event_types: Vec<String>,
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
    let mut validation = Validation::new();
    if let Err(message) = check_url(&request.url, api.production) {
        validation.add("url", message);
    }
    let unknown = request
        .event_types
        .iter()
        .any(|event_type| !EVENT_TYPES.contains(&event_type.as_str()));
    if request.event_types.is_empty() || unknown {
        validation.add(
            "event_types",
            format!("must list one or more of {}", EVENT_TYPES.join(", ")),
        );
    }
    if let Some(error) = validation.finish() {
        return error_response(&error, None);
    }

    let created = api
        .q
        .create_endpoint(CreateEndpointParams {
            id: Uuid::now_v7(),
            user_id: user.id,
            url: request.url,
            event_types: request.event_types,
            secret: signature::new_secret(),
        })
        .await;
    match created {
        Ok(endpoint) => json_response(StatusCode::CREATED, &endpoint),
        Err(error) => error_response(&AppError::internal(error).context("create endpoint"), None),
    }
}

async fn list(State(api): State<Arc<Api>>, headers: HeaderMap) -> Response {
    let user = match caller(&api, &headers) {
        Ok(user) => user,
        Err(response) => return response,
    };
    match api.q.list_endpoints(user.id).await {
        Ok(endpoints) => json_response(
            StatusCode::OK,
            &serde_json::json!({ "endpoints": endpoints }),
        ),
        Err(error) => error_response(&AppError::internal(error).context("list endpoints"), None),
    }
}

async fn delete_endpoint(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let user = match caller(&api, &headers) {
        Ok(user) => user,
        Err(response) => return response,
    };
    let Ok(id) = Uuid::parse_str(&id) else {
        return error_response(&endpoint_not_found(), None);
    };
    match api
        .q
        .delete_endpoint(DeleteEndpointParams {
            id,
            user_id: user.id,
        })
        .await
    {
        Ok(0) => error_response(&endpoint_not_found(), None),
        Ok(_) => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .expect("a valid response"),
        Err(error) => error_response(&AppError::internal(error).context("delete endpoint"), None),
    }
}

async fn deliveries(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let user = match caller(&api, &headers) {
        Ok(user) => user,
        Err(response) => return response,
    };
    let Some(endpoint) = query
        .get("endpoint")
        .and_then(|value| Uuid::parse_str(value).ok())
    else {
        let mut validation = Validation::new();
        validation.add("endpoint", "must be the ID of one of your endpoints");
        return error_response(&validation.finish().expect("a recorded field"), None);
    };
    match api
        .q
        .list_deliveries(ListDeliveriesParams {
            user_id: user.id,
            endpoint_id: endpoint,
        })
        .await
    {
        Ok(log) => json_response(StatusCode::OK, &serde_json::json!({ "deliveries": log })),
        Err(error) => error_response(&AppError::internal(error).context("list deliveries"), None),
    }
}

async fn replay(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let user = match caller(&api, &headers) {
        Ok(user) => user,
        Err(response) => return response,
    };
    let Ok(id) = Uuid::parse_str(&id) else {
        return error_response(&delivery_not_found(), None);
    };
    match api
        .q
        .replay(ReplayParams {
            id,
            user_id: user.id,
        })
        .await
    {
        Ok(0) => error_response(&delivery_not_found(), None),
        Ok(_) => {
            (api.wake)();
            json_response(
                StatusCode::ACCEPTED,
                &serde_json::json!({ "id": id.to_string(), "state": "pending" }),
            )
        }
        Err(error) => error_response(&AppError::internal(error).context("replay delivery"), None),
    }
}
