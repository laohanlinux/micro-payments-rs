//! Webhook endpoints, deliveries, and replays.

use std::sync::Arc;

use sqlx::PgPool;
use uuid::Uuid;

use micro_payments_rs::{
    events::transfer as transfer_events,
    platform::errors::{AppError, Validation},
};

use crate::{
    dao::{
        self as dbw, CreateEndpointParams, DeleteEndpointParams, DeliverySummary, EndpointSummary,
        ListDeliveriesParams, ReplayParams, WebhookEndpoint,
    },
    domain::{client::check_url, signature},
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

/// Handles the webhook API's requests.
#[derive(Clone)]
pub struct Service {
    pool: PgPool,
    production: bool,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Service {
    pub fn new(pool: PgPool, production: bool, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            pool,
            production,
            wake,
        }
    }

    /// Registers a URL to receive signed transfer events.
    pub async fn create_endpoint(
        &self,
        user_id: Uuid,
        url: String,
        event_types: Vec<String>,
    ) -> Result<WebhookEndpoint, AppError> {
        let mut validation = Validation::new();
        if let Err(message) = check_url(&url, self.production) {
            validation.add("url", message);
        }
        let unknown = event_types
            .iter()
            .any(|event_type| !EVENT_TYPES.contains(&event_type.as_str()));
        if event_types.is_empty() || unknown {
            validation.add(
                "event_types",
                format!("must list one or more of {}", EVENT_TYPES.join(", ")),
            );
        }
        if let Some(error) = validation.finish() {
            return Err(error);
        }

        dbw::create_endpoint(
            &self.pool,
            CreateEndpointParams {
                id: Uuid::now_v7(),
                user_id,
                url,
                event_types,
                secret: signature::new_secret(),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("create endpoint"))
    }

    /// Returns the caller's endpoints, without their secrets.
    pub async fn list_endpoints(&self, user_id: Uuid) -> Result<Vec<EndpointSummary>, AppError> {
        dbw::list_endpoints(&self.pool, user_id)
            .await
            .map_err(|error| AppError::internal(error).context("list endpoints"))
    }

    /// Removes one of the caller's endpoints.
    pub async fn delete_endpoint(&self, user_id: Uuid, id: Uuid) -> Result<(), AppError> {
        match dbw::delete_endpoint(&self.pool, DeleteEndpointParams { id, user_id }).await {
            Ok(0) => Err(endpoint_not_found()),
            Ok(_) => Ok(()),
            Err(error) => Err(AppError::internal(error).context("delete endpoint")),
        }
    }

    /// Returns recent deliveries to one of the caller's endpoints.
    pub async fn list_deliveries(
        &self,
        user_id: Uuid,
        endpoint_id: Uuid,
    ) -> Result<Vec<DeliverySummary>, AppError> {
        dbw::list_deliveries(
            &self.pool,
            ListDeliveriesParams {
                user_id,
                endpoint_id,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("list deliveries"))
    }

    /// Makes a delivery pending again.
    pub async fn replay(&self, user_id: Uuid, id: Uuid) -> Result<(), AppError> {
        match dbw::replay(&self.pool, ReplayParams { id, user_id }).await {
            Ok(0) => Err(delivery_not_found()),
            Ok(_) => {
                (self.wake)();
                Ok(())
            }
            Err(error) => Err(AppError::internal(error).context("replay delivery")),
        }
    }
}
