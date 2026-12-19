//! `AuthService.Login`: checks credentials and starts a token family.

use rust_micro::Context;

use crate::handler::auth_service::{AuthServiceHandler, micro, pb, tokens_pb};

pub async fn handle(
    handler: &AuthServiceHandler,
    _ctx: Context,
    request: pb::LoginRequest,
) -> rust_micro::Result<pb::LoginResponse> {
    let tokens = handler
        .service()
        .login(&request.email, &request.password)
        .await
        .map_err(micro)?;
    Ok(pb::LoginResponse {
        tokens: Some(tokens_pb(tokens)),
    })
}
