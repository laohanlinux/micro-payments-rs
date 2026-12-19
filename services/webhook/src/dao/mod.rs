//! Data access for the webhook service's PostgreSQL tables.

pub mod delivery;
pub mod endpoint;

pub use delivery::{
    ClaimedDelivery, DeliverySummary, FanOutParams, ListDeliveriesParams, RecordAttemptParams,
    ReplayParams, WebhookDelivery, claim_due, fan_out, list_deliveries, record_attempt, replay,
};
pub use endpoint::{
    CreateEndpointParams, DeleteEndpointParams, EndpointSummary, WebhookEndpoint, create_endpoint,
    delete_endpoint, list_endpoints,
};
