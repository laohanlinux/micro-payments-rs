//! Where to reach a user: the auth service owns email addresses.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    notification::message::{permanent, transient},
    platform::{errors::AppError, micro},
};

#[derive(Serialize)]
struct GetUserRequest {
    id: String,
}

#[derive(Deserialize)]
struct GetUserResponse {
    email: String,
}

/// Knows where to reach a user. Events carry user IDs, never addresses: an
/// address can change, and events stay in the stream for a month.
#[rust_micro::async_trait]
pub trait Users: Send + Sync {
    async fn email(&self, id: Uuid) -> Result<String, AppError>;
}

/// Asks the auth service over rust-micro RPC.
#[derive(Clone)]
pub struct AuthRpcUsers {
    client: rust_micro::client::Client,
}

impl AuthRpcUsers {
    pub fn new(client: rust_micro::client::Client) -> Self {
        Self { client }
    }
}

#[rust_micro::async_trait]
impl Users for AuthRpcUsers {
    async fn email(&self, id: Uuid) -> Result<String, AppError> {
        let ctx = micro::call_context();
        let response: GetUserResponse = self
            .client
            .call_with_context(
                &ctx,
                "auth",
                "Auth.GetUser",
                &GetUserRequest { id: id.to_string() },
            )
            .await
            .map_err(|error| match error.code {
                404 => permanent(format!("user {id} not found")),
                _ => transient(format!("auth: {}", error.detail)),
            })?;
        Ok(response.email)
    }
}
