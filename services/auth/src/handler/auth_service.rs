//! `auth.v1.AuthService` gRPC handler: maps each RPC method to the domain.

use std::sync::Arc;

use payments_shared::{
    platform::{
        authn::{self, Verifier},
        errors::{AppError, Validation},
        micro,
    },
    proto::generated::services::{AuthServiceService, register_auth_service},
};
use prost_types::Timestamp;
use rust_micro::Context;
use uuid::Uuid;

use crate::domain::{ManagedUser, Service, Tokens, User};

pub mod pb {
    pub use payments_shared::proto::generated::auth::v1::*;
}

pub use payments_shared::proto::generated::services::AuthServiceClient;

#[derive(Clone)]
pub struct AuthServiceHandler {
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
        Arc::new(AuthServiceHandler {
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

fn datetime_from_pb(
    value: Option<prost_types::Timestamp>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let value = value?;
    let nanos = u32::try_from(value.nanos).ok()?;
    chrono::DateTime::from_timestamp(value.seconds, nanos)
}

fn user_pb(user: User) -> pb::User {
    pb::User {
        id: user.id.to_string(),
        email: user.email,
        created_at: Some(timestamp(user.created_at)),
    }
}

fn admin_user_pb(user: ManagedUser) -> pb::AdminUser {
    pb::AdminUser {
        id: user.id.to_string(),
        email: user.email,
        roles: user.roles,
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

fn audit_entry_pb(
    entry: crate::domain::audit::Entry,
) -> Result<pb::AuditLogEntry, rust_micro::Error> {
    let details = serde_json::to_string(&entry.details)
        .map_err(|error| micro(AppError::internal(error).context("encode audit details")))?;
    Ok(pb::AuditLogEntry {
        id: entry.id,
        at: Some(timestamp(entry.at)),
        actor: entry.actor,
        action: entry.action,
        target: entry.target,
        details,
        client: entry.client,
        request_id: entry.request_id,
        trace_id: entry.trace_id,
    })
}

impl AuthServiceHandler {
    async fn require_admin(&self, ctx: &Context) -> Result<Uuid, rust_micro::Error> {
        let id = caller(ctx, &self.verifier)?;
        let is_admin = self.service.is_admin(id).await.map_err(micro)?;
        if is_admin {
            Ok(id)
        } else {
            Err(micro(
                AppError::forbidden().detail("only an admin may do this"),
            ))
        }
    }
}

#[rust_micro::async_trait]
impl AuthServiceService for AuthServiceHandler {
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

    async fn get_user(
        &self,
        _ctx: Context,
        request: pb::GetUserRequest,
    ) -> rust_micro::Result<pb::GetUserResponse> {
        let id =
            Uuid::parse_str(&request.id).map_err(|_| micro(crate::domain::user_not_found()))?;
        let user = self.service.user(id).await.map_err(micro)?;
        Ok(pb::GetUserResponse {
            user: Some(user_pb(user)),
        })
    }

    async fn list_users(
        &self,
        ctx: Context,
        request: pb::ListUsersRequest,
    ) -> rust_micro::Result<pb::ListUsersResponse> {
        self.require_admin(&ctx).await?;
        let cursor = (!request.cursor.trim().is_empty()).then_some(request.cursor.as_str());
        let page = self
            .service
            .list_users(
                &request.query,
                &request.role,
                cursor,
                i64::from(request.limit),
            )
            .await
            .map_err(micro)?;
        Ok(pb::ListUsersResponse {
            users: page.users.into_iter().map(admin_user_pb).collect(),
            next_cursor: page.next_cursor.unwrap_or_default(),
        })
    }

    async fn set_user_roles(
        &self,
        ctx: Context,
        request: pb::SetUserRolesRequest,
    ) -> rust_micro::Result<pb::SetUserRolesResponse> {
        let actor = self.require_admin(&ctx).await?;
        let target = Uuid::parse_str(&request.user_id).map_err(|_| {
            let mut validation = Validation::new();
            validation.add("user_id", "must be a user ID");
            micro(validation.finish().expect("a recorded field"))
        })?;
        let updated = self
            .service
            .set_roles(actor, target, &request.roles)
            .await
            .map_err(micro)?;
        Ok(pb::SetUserRolesResponse {
            user: Some(admin_user_pb(updated)),
        })
    }

    async fn list_audit_log(
        &self,
        ctx: Context,
        request: pb::ListAuditLogRequest,
    ) -> rust_micro::Result<pb::ListAuditLogResponse> {
        self.require_admin(&ctx).await?;
        let mut validation = Validation::new();
        let from = match request.from {
            Some(value) => match datetime_from_pb(Some(value)) {
                Some(time) => Some(time),
                None => {
                    validation.add("from", "must be a valid timestamp");
                    None
                }
            },
            None => None,
        };
        let to = match request.to {
            Some(value) => match datetime_from_pb(Some(value)) {
                Some(time) => Some(time),
                None => {
                    validation.add("to", "must be a valid timestamp");
                    None
                }
            },
            None => None,
        };
        if let Some(error) = validation.finish() {
            return Err(micro(error));
        }
        let cursor = (!request.cursor.trim().is_empty()).then_some(request.cursor.as_str());
        let filter = crate::domain::audit::Filter {
            query: request.query,
            action: request.action,
            from,
            to,
        };
        let page = self
            .service
            .list_audit(filter, cursor, i64::from(request.limit))
            .await
            .map_err(micro)?;
        let entries = page
            .entries
            .into_iter()
            .map(audit_entry_pb)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(pb::ListAuditLogResponse {
            entries,
            next_cursor: page.next_cursor.unwrap_or_default(),
        })
    }
}
