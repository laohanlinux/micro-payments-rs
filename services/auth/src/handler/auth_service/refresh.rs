//! `AuthService.Refresh`: rotates a refresh token.

use rust_micro::Context;

use crate::handler::auth_service::{AuthServiceHandler, micro, pb, tokens_pb};

pub async fn handle(
    handler: &AuthServiceHandler,
    _ctx: Context,
    request: pb::RefreshRequest,
) -> rust_micro::Result<pb::RefreshResponse> {
    let tokens = handler
        .service()
        .refresh(&request.refresh_token)
        .await
        .map_err(micro)?;
    Ok(pb::RefreshResponse {
        tokens: Some(tokens_pb(tokens)),
    })
}
