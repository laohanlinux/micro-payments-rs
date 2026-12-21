//! `webhook.v1.WebhookService` gRPC handler: maps each RPC method to the
//! domain.

use std::sync::Arc;

use rust_micro::Context;
use uuid::Uuid;

use payments_shared::{
    platform::{authn::Verifier, errors::Validation},
    proto::generated::services::{WebhookServiceService, register_webhook_service},
};

use super::common::{caller, finish, pb, scoped, timestamp};
use crate::{
    dao::{DeliverySummary, EndpointSummary, WebhookEndpoint},
    domain::service::{Service, delivery_not_found, endpoint_not_found},
};

pub use payments_shared::proto::generated::services::WebhookServiceClient;

#[derive(Clone)]
pub struct WebhookServiceHandler {
    service: Service,
    verifier: Arc<Verifier>,
}

/// Registers `WebhookService` on a rust-micro server.
pub fn register(
    server: &rust_micro::server::Server,
    service: Service,
    verifier: Verifier,
) -> rust_micro::Result<()> {
    register_webhook_service(
        server,
        Arc::new(WebhookServiceHandler {
            service,
            verifier: Arc::new(verifier),
        }),
    )
}

fn endpoint_pb(endpoint: WebhookEndpoint) -> pb::WebhookEndpoint {
    pb::WebhookEndpoint {
        id: endpoint.id.to_string(),
        user_id: endpoint.user_id.to_string(),
        url: endpoint.url,
        event_types: endpoint.event_types,
        secret: endpoint.secret,
        created_at: Some(timestamp(endpoint.created_at)),
    }
}

fn summary_pb(summary: EndpointSummary) -> pb::EndpointSummary {
    pb::EndpointSummary {
        id: summary.id.to_string(),
        url: summary.url,
        event_types: summary.event_types,
        created_at: Some(timestamp(summary.created_at)),
    }
}

fn delivery_pb(delivery: DeliverySummary) -> pb::DeliverySummary {
    pb::DeliverySummary {
        id: delivery.id.to_string(),
        event_id: delivery.event_id.to_string(),
        event_type: delivery.event_type,
        state: delivery.state,
        attempts: delivery.attempts,
        last_status: delivery.last_status,
        last_error: delivery.last_error,
        last_response_ms: delivery.last_response_ms,
        next_attempt_at: Some(timestamp(delivery.next_attempt_at)),
        created_at: Some(timestamp(delivery.created_at)),
    }
}

#[rust_micro::async_trait]
impl WebhookServiceService for WebhookServiceHandler {
    async fn create_endpoint(
        &self,
        ctx: Context,
        request: pb::CreateEndpointRequest,
    ) -> rust_micro::Result<pb::CreateEndpointResponse> {
        finish(
            scoped(&ctx, "/webhook.v1.WebhookService/CreateEndpoint", async {
                let user = caller(&ctx, &self.verifier)?;
                let endpoint = self
                    .service
                    .create_endpoint(user, request.url, request.event_types)
                    .await?;
                Ok(pb::CreateEndpointResponse {
                    endpoint: Some(endpoint_pb(endpoint)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn list_endpoints(
        &self,
        ctx: Context,
        _request: pb::ListEndpointsRequest,
    ) -> rust_micro::Result<pb::ListEndpointsResponse> {
        finish(
            scoped(&ctx, "/webhook.v1.WebhookService/ListEndpoints", async {
                let user = caller(&ctx, &self.verifier)?;
                let endpoints = self.service.list_endpoints(user).await?;
                Ok(pb::ListEndpointsResponse {
                    endpoints: endpoints.into_iter().map(summary_pb).collect(),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn delete_endpoint(
        &self,
        ctx: Context,
        request: pb::DeleteEndpointRequest,
    ) -> rust_micro::Result<pb::DeleteEndpointResponse> {
        finish(
            scoped(&ctx, "/webhook.v1.WebhookService/DeleteEndpoint", async {
                let user = caller(&ctx, &self.verifier)?;
                let id = Uuid::parse_str(&request.endpoint_id).map_err(|_| endpoint_not_found())?;
                self.service.delete_endpoint(user, id).await?;
                Ok(pb::DeleteEndpointResponse { result: None })
            })
            .await,
        )
    }

    async fn list_deliveries(
        &self,
        ctx: Context,
        request: pb::ListDeliveriesRequest,
    ) -> rust_micro::Result<pb::ListDeliveriesResponse> {
        finish(
            scoped(&ctx, "/webhook.v1.WebhookService/ListDeliveries", async {
                let user = caller(&ctx, &self.verifier)?;
                let endpoint = Uuid::parse_str(&request.endpoint_id).map_err(|_| {
                    let mut validation = Validation::new();
                    validation.add("endpoint", "must be the ID of one of your endpoints");
                    validation.finish().expect("a recorded field")
                })?;
                let deliveries = self.service.list_deliveries(user, endpoint).await?;
                Ok(pb::ListDeliveriesResponse {
                    deliveries: deliveries.into_iter().map(delivery_pb).collect(),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn replay_delivery(
        &self,
        ctx: Context,
        request: pb::ReplayDeliveryRequest,
    ) -> rust_micro::Result<pb::ReplayDeliveryResponse> {
        finish(
            scoped(&ctx, "/webhook.v1.WebhookService/ReplayDelivery", async {
                let user = caller(&ctx, &self.verifier)?;
                let id = Uuid::parse_str(&request.delivery_id).map_err(|_| delivery_not_found())?;
                self.service.replay(user, id).await?;
                Ok(pb::ReplayDeliveryResponse {
                    id: id.to_string(),
                    state: "pending".to_owned(),
                    result: None,
                })
            })
            .await,
        )
    }
}
