//! Where to reach a user: the auth service owns email addresses.

use std::time::Duration;

use serde::Deserialize;
use uuid::Uuid;

use crate::{
    notification::message::{permanent, transient},
    platform::{errors::AppError, request_context},
};

/// Knows where to reach a user. Events carry user IDs, never addresses: an
/// address can change, and events stay in the stream for a month.
#[rust_micro::async_trait]
pub trait Users: Send + Sync {
    async fn email(&self, id: Uuid) -> Result<String, AppError>;
}

/// Asks the auth service, which owns users.
#[derive(Clone)]
pub struct AuthUsers {
    pub base_url: String,
    pub client: reqwest::Client,
}

impl AuthUsers {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self::with_client(
            base_url,
            reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .expect("the HTTP client configuration is valid"),
        )
    }

    /// Uses an existing client, for example one configured for mTLS.
    pub fn with_client(base_url: impl Into<String>, client: reqwest::Client) -> Self {
        Self {
            base_url: base_url.into(),
            client,
        }
    }
}

#[derive(Deserialize)]
struct UserResponse {
    email: String,
}

#[rust_micro::async_trait]
impl Users for AuthUsers {
    async fn email(&self, id: Uuid) -> Result<String, AppError> {
        let url = format!(
            "{}/internal/users/{id}",
            self.base_url.trim_end_matches('/')
        );
        let mut request = self.client.get(url);
        if let Some(trace) = request_context::trace() {
            request = request.header("traceparent", trace.traceparent());
        }
        let response = request
            .send()
            .await
            .map_err(|error| transient(format!("auth: {error}")))?;
        match response.status().as_u16() {
            200 => {}
            404 => return Err(permanent(format!("user {id} not found"))),
            status => return Err(transient(format!("auth: HTTP {status}"))),
        }
        let user: UserResponse = response
            .json()
            .await
            .map_err(|error| transient(format!("auth: decode user: {error}")))?;
        Ok(user.email)
    }
}
