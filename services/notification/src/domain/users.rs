//! Where to reach a user: the auth service owns email addresses.

use uuid::Uuid;

use payments_shared::{
    platform::{errors::AppError, micro, rpc},
    proto::generated::{auth::v1 as pb, services::AuthServiceClient},
};

use crate::domain::message::{permanent, transient};

/// Knows where to reach a user. Events carry user IDs, never addresses: an
/// address can change, and events stay in the stream for a month.
#[rust_micro::async_trait]
pub trait Users: Send + Sync {
    async fn email(&self, id: Uuid) -> Result<String, AppError>;
}

/// Asks the auth service over rust-micro gRPC.
#[derive(Clone)]
pub struct AuthRpcUsers {
    client: AuthServiceClient,
}

impl AuthRpcUsers {
    pub fn new(client: AuthServiceClient) -> Self {
        Self { client }
    }
}

#[rust_micro::async_trait]
impl Users for AuthRpcUsers {
    async fn email(&self, id: Uuid) -> Result<String, AppError> {
        let response = rpc::check(
            self.client
                .get_user(
                    &micro::call_context(),
                    &pb::GetUserRequest { id: id.to_string() },
                )
                .await,
        )
        .map_err(|error| {
            if error.status() == 404 {
                permanent(format!("user {id} not found"))
            } else {
                transient(format!("auth: {}", error.message()))
            }
        })?;
        response
            .user
            .map(|user| user.email)
            .ok_or_else(|| transient("auth: GetUser returned no user".to_owned()))
    }
}
