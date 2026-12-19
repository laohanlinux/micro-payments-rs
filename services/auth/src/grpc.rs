//! The auth API over rust-micro RPC, with protobuf payloads generated from
//! `proto/auth/v1/auth.proto`.

use std::sync::Arc;

use prost_types::Timestamp;
use rust_micro::Context;
use uuid::Uuid;

use crate::service::{Service, Tokens, User};
use micro_payments_rs::platform::{
    authn::{self, Verifier},
    errors::AppError,
    micro,
};

pub use micro_payments_rs::proto::generated::services::AuthServiceClient;

pub mod pb {
    pub use micro_payments_rs::proto::generated::auth::v1::*;
}

use micro_payments_rs::proto::generated::services::{AuthServiceService, register_auth_service};

#[derive(Clone)]
pub struct AuthGrpc {
    service: Service,
    verifier: Arc<Verifier>,
}

/// Registers `AuthService` on a rust-micro server.
pub fn register(
    server: &rust_micro::server::Server,
    service: Service,
    verifier: Verifier,
) -> rust_micro::Result<()> {
    register_auth_service(
        server,
        Arc::new(AuthGrpc {
            service,
            verifier: Arc::new(verifier),
        }),
    )
}

fn micro(error: AppError) -> rust_micro::Error {
    micro::app_error(error, "auth")
}

fn caller(ctx: &Context, verifier: &Verifier) -> Result<Uuid, rust_micro::Error> {
    let value = ctx.value("authorization").unwrap_or("");
    let token = authn::bearer(value);
    if token.is_empty() {
        return Err(micro(authn::missing_token()));
    }
    verifier.verify(token).map(|user| user.id).map_err(micro)
}

fn timestamp(value: chrono::DateTime<chrono::Utc>) -> Timestamp {
    Timestamp {
        seconds: value.timestamp(),
        nanos: value.timestamp_subsec_nanos() as i32,
    }
}

fn user_pb(user: User) -> pb::User {
    pb::User {
        id: user.id.to_string(),
        email: user.email,
        created_at: Some(timestamp(user.created_at)),
    }
}

fn tokens_pb(tokens: Tokens) -> pb::Tokens {
    pb::Tokens {
        access_token: tokens.access,
        expires_in: tokens.expires_in.as_secs() as i64,
        refresh_token: tokens.refresh,
    }
}

#[rust_micro::async_trait]
impl AuthServiceService for AuthGrpc {
    async fn register(
        &self,
        _ctx: Context,
        request: pb::RegisterRequest,
    ) -> rust_micro::Result<pb::RegisterResponse> {
        let user = self
            .service
            .register(&request.email, &request.password)
            .await
            .map_err(micro)?;
        Ok(pb::RegisterResponse {
            user: Some(user_pb(user)),
        })
    }

    async fn login(
        &self,
        _ctx: Context,
        request: pb::LoginRequest,
    ) -> rust_micro::Result<pb::LoginResponse> {
        let tokens = self
            .service
            .login(&request.email, &request.password)
            .await
            .map_err(micro)?;
        Ok(pb::LoginResponse {
            tokens: Some(tokens_pb(tokens)),
        })
    }

    async fn refresh(
        &self,
        _ctx: Context,
        request: pb::RefreshRequest,
    ) -> rust_micro::Result<pb::RefreshResponse> {
        let tokens = self
            .service
            .refresh(&request.refresh_token)
            .await
            .map_err(micro)?;
        Ok(pb::RefreshResponse {
            tokens: Some(tokens_pb(tokens)),
        })
    }

    async fn logout(
        &self,
        _ctx: Context,
        request: pb::LogoutRequest,
    ) -> rust_micro::Result<pb::LogoutResponse> {
        self.service
            .logout(&request.refresh_token)
            .await
            .map_err(micro)?;
        Ok(pb::LogoutResponse {})
    }

    async fn me(
        &self,
        ctx: Context,
        _request: pb::MeRequest,
    ) -> rust_micro::Result<pb::MeResponse> {
        let id = caller(&ctx, &self.verifier)?;
        let user = self.service.user(id).await.map_err(micro)?;
        Ok(pb::MeResponse {
            user: Some(user_pb(user)),
        })
    }
}
