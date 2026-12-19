//! `AuthService.Me`: returns the bearer token's user.

use rust_micro::Context;

use crate::handler::auth_service::{AuthServiceHandler, caller, micro, pb, user_pb};

pub async fn handle(
    handler: &AuthServiceHandler,
    ctx: Context,
    _request: pb::MeRequest,
) -> rust_micro::Result<pb::MeResponse> {
    let id = caller(&ctx, handler.verifier())?;
    let user = handler.service().user(id).await.map_err(micro)?;
    Ok(pb::MeResponse {
        user: Some(user_pb(user)),
    })
}
