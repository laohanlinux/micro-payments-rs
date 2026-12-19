//! The webhook's routes over rust-micro gRPC. This only translates protobuf
//! to the public JSON.

use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use chrono::{DateTime, Utc};
use prost_types::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::from_rpc;
use micro_payments_rs::{
    platform::{
        errors::{AppError, Validation},
        http::{decode_json, error_response, json_response},
        request_context,
    },
    proto::generated::{services::WebhookServiceClient, webhook::v1 as pb},
};

const WEBHOOK_DEADLINE: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct WebhookAPI {
    client: Option<WebhookServiceClient>,
}

impl WebhookAPI {
    pub fn new(client: Option<WebhookServiceClient>) -> Self {
        Self { client }
    }

    fn client(&self) -> Result<&WebhookServiceClient, AppError> {
        self.client.as_ref().ok_or_else(|| {
            AppError::internal(std::io::Error::other("webhook client is not configured"))
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRequest {
    url: String,
    event_types: Vec<String>,
}

#[derive(Serialize)]
struct EndpointJson {
    id: String,
    user_id: String,
    url: String,
    event_types: Vec<String>,
    secret: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct EndpointSummaryJson {
    id: String,
    url: String,
    event_types: Vec<String>,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct EndpointsJson {
    endpoints: Vec<EndpointSummaryJson>,
}

#[derive(Serialize)]
struct DeliveryJson {
    id: String,
    event_id: String,
    event_type: String,
    state: String,
    attempts: i32,
    last_status: i32,
    last_error: String,
    last_response_ms: i32,
    next_attempt_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct DeliveriesJson {
    deliveries: Vec<DeliveryJson>,
}

#[derive(Serialize)]
struct ReplayJson {
    id: String,
    state: String,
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
    ctx.set_deadline(WEBHOOK_DEADLINE);
    ctx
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
            HeaderValue::from_static(challenge),
        );
    }
    response
}

fn rpc_error(error: rust_micro::Error) -> Response {
    if error.code == 401 {
        unauthorized(error)
    } else {
        error_response(&from_rpc(error), None)
    }
}

fn to_timestamp(value: Option<Timestamp>) -> DateTime<Utc> {
    value
        .and_then(|time| {
            DateTime::from_timestamp(time.seconds, u32::try_from(time.nanos).unwrap_or(0))
        })
        .unwrap_or_default()
}

fn to_endpoint(endpoint: Option<pb::WebhookEndpoint>) -> EndpointJson {
    match endpoint {
        Some(endpoint) => EndpointJson {
            id: endpoint.id,
            user_id: endpoint.user_id,
            url: endpoint.url,
            event_types: endpoint.event_types,
            secret: endpoint.secret,
            created_at: to_timestamp(endpoint.created_at),
        },
        None => EndpointJson {
            id: String::new(),
            user_id: String::new(),
            url: String::new(),
            event_types: Vec::new(),
            secret: String::new(),
            created_at: DateTime::default(),
        },
    }
}

fn to_summary(summary: pb::EndpointSummary) -> EndpointSummaryJson {
    EndpointSummaryJson {
        id: summary.id,
        url: summary.url,
        event_types: summary.event_types,
        created_at: to_timestamp(summary.created_at),
    }
}

fn to_delivery(delivery: pb::DeliverySummary) -> DeliveryJson {
    DeliveryJson {
        id: delivery.id,
        event_id: delivery.event_id,
        event_type: delivery.event_type,
        state: delivery.state,
        attempts: delivery.attempts,
        last_status: delivery.last_status,
        last_error: delivery.last_error,
        last_response_ms: delivery.last_response_ms,
        next_attempt_at: to_timestamp(delivery.next_attempt_at),
        created_at: to_timestamp(delivery.created_at),
    }
}

pub async fn create(
    State(api): State<Arc<WebhookAPI>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request = match decode_json::<CreateRequest>(&body) {
        Ok(request) => request,
        Err(error) => return error_response(&error, None),
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match client
        .create_endpoint(
            &call_context(&headers),
            &pb::CreateEndpointRequest {
                url: request.url,
                event_types: request.event_types,
            },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    json_response(StatusCode::CREATED, &to_endpoint(response.endpoint))
}

pub async fn list(State(api): State<Arc<WebhookAPI>>, headers: HeaderMap) -> Response {
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match client
        .list_endpoints(&call_context(&headers), &pb::ListEndpointsRequest {})
        .await
    {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    json_response(
        StatusCode::OK,
        &EndpointsJson {
            endpoints: response.endpoints.into_iter().map(to_summary).collect(),
        },
    )
}

pub async fn delete_endpoint(
    State(api): State<Arc<WebhookAPI>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    match client
        .delete_endpoint(
            &call_context(&headers),
            &pb::DeleteEndpointRequest { endpoint_id: id },
        )
        .await
    {
        Ok(_) => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .expect("a valid response"),
        Err(error) => rpc_error(error),
    }
}

pub async fn deliveries(
    State(api): State<Arc<WebhookAPI>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let Some(endpoint) = query
        .get("endpoint")
        .and_then(|value| Uuid::parse_str(value).ok())
    else {
        let mut validation = Validation::new();
        validation.add("endpoint", "must be the ID of one of your endpoints");
        return error_response(&validation.finish().expect("a recorded field"), None);
    };
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match client
        .list_deliveries(
            &call_context(&headers),
            &pb::ListDeliveriesRequest {
                endpoint_id: endpoint.to_string(),
            },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    json_response(
        StatusCode::OK,
        &DeliveriesJson {
            deliveries: response.deliveries.into_iter().map(to_delivery).collect(),
        },
    )
}

pub async fn replay(
    State(api): State<Arc<WebhookAPI>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let client = match api.client() {
        Ok(client) => client,
        Err(error) => return error_response(&error, None),
    };
    let response = match client
        .replay_delivery(
            &call_context(&headers),
            &pb::ReplayDeliveryRequest { delivery_id: id },
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return rpc_error(error),
    };
    json_response(
        StatusCode::ACCEPTED,
        &ReplayJson {
            id: response.id,
            state: response.state,
        },
    )
}
