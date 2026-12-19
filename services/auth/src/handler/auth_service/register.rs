//! `AuthService.Register`: creates a user.

use rust_micro::Context;

use crate::handler::auth_service::{AuthServiceHandler, micro, pb, user_pb};

pub async fn handle(
    handler: &AuthServiceHandler,
    _ctx: Context,
    request: pb::RegisterRequest,
) -> rust_micro::Result<pb::RegisterResponse> {
    let user = handler
        .service()
        .register(&request.email, &request.password)
        .await
        .map_err(micro)?;
    Ok(pb::RegisterResponse {
        user: Some(user_pb(user)),
    })
}
