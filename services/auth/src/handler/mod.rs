//! Transport handlers: map rust-micro RPC requests to auth's domain.

pub mod auth_service;
pub mod get_user;

pub use auth_service::AuthServiceClient;

/// Registers `AuthService` on a rust-micro server.
pub fn register_grpc(
    server: &rust_micro::server::Server,
    service: crate::domain::Service,
    verifier: micro_payments_rs::platform::authn::Verifier,
) -> rust_micro::Result<()> {
    auth_service::register(server, service, verifier)
}

/// Registers `Auth.GetUser` on a rust-micro server.
pub fn register_rpc(
    server: &rust_micro::server::Server,
    service: crate::domain::Service,
) -> rust_micro::Result<()> {
    get_user::register(server, service)
}
