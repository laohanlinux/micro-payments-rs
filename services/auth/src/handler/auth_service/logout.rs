//! `AuthService.Logout`: ends a refresh-token family.

use rust_micro::Context;

use crate::handler::auth_service::{AuthServiceHandler, micro, pb};

pub async fn handle(
    handler: &AuthServiceHandler,
    _ctx: Context,
    request: pb::LogoutRequest,
) -> rust_micro::Result<pb::LogoutResponse> {
    handler
        .service()
        .logout(&request.refresh_token)
        .await
        .map_err(micro)?;
    Ok(pb::LogoutResponse {})
}
