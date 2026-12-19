//! The `Auth.GetUser` JSON RPC handler for notification.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::{Service, user_not_found};
use micro_payments_rs::platform::micro;

/// Request for one user, by ID.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetUserRequest {
    pub id: String,
}

/// The user's public fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetUserResponse {
    pub id: Uuid,
    pub email: String,
    pub created_at: DateTime<Utc>,
}

/// Registers the auth RPC endpoints on `server`.
pub fn register(server: &rust_micro::server::Server, service: Service) -> rust_micro::Result<()> {
    let service = Arc::new(service);
    server.handle(micro::json_handler(
        "Auth.GetUser",
        move |_ctx, request: GetUserRequest| {
            let service = Arc::clone(&service);
            async move {
                let id = Uuid::parse_str(&request.id)
                    .map_err(|_| micro::app_error(user_not_found(), "auth"))?;
                let user = service
                    .user(id)
                    .await
                    .map_err(|error| micro::app_error(error, "auth"))?;
                Ok(GetUserResponse {
                    id: user.id,
                    email: user.email,
                    created_at: user.created_at,
                })
            }
        },
    ))
}
