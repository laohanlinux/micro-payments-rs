//! The auth rust-micro service: `AuthService` for the gateway and
//! `Auth.GetUser` for notification over mTLS gRPC, plus the `auth-ops` HTTP
//! listener for probes and metrics.

use std::{sync::Arc, time::Duration};

use axum::Router;
use micro_payments_rs::platform::{authn::Verifier, errors::AppError, micro, mtls};

use crate::{
    domain::Service,
    handler::{auth_service, get_user},
};
use rust_micro::{
    cmd::Config, registry::Registry, service::Service as MicroService, transport::Transport, web,
};

/// Canonical rust-micro service name.
pub const NAME: &str = "auth";

/// Probes and metrics HTTP listener name.
pub const OPS_NAME: &str = "auth-ops";

/// Builds the mTLS gRPC service that exposes `AuthService` and `Auth.GetUser`.
///
/// # Errors
/// Fails when the service cannot be built or the endpoints cannot be registered.
pub fn rpc(
    config: &Config,
    address: &str,
    registry: Arc<dyn Registry>,
    transport: Arc<dyn Transport>,
    service: Service,
    verifier: Verifier,
) -> Result<MicroService, AppError> {
    let mut rpc_config = config.clone();
    rpc_config.server_address = micro::listen_address(address).0;
    rpc_config.transport = "grpc".to_owned();
    let rpc = MicroService::builder()
        .name(NAME)
        .version(env!("CARGO_PKG_VERSION"))
        .handle_signal(false)
        .registry(registry)
        .transport(transport)
        .from_config(rpc_config)
        .wrap_handler(micro::context_wrapper())
        .wrap_handler(mtls::grpc_authorizer(&[
            ("AuthService", &["gateway"]),
            ("Auth", &["notification"]),
        ]))
        .build()
        .map_err(|error| AppError::internal(error).context("auth rpc service"))?;
    auth_service::register(rpc.server(), service.clone(), verifier)
        .map_err(|error| AppError::internal(error).context("auth grpc handlers"))?;
    get_user::register(rpc.server(), service)
        .map_err(|error| AppError::internal(error).context("auth rpc handlers"))?;
    Ok(rpc)
}

/// Builds the HTTP listener registered as `auth-ops`.
pub fn ops(
    address: &str,
    router: Router,
    registry: Arc<dyn Registry>,
    shutdown_timeout: Duration,
) -> web::Service {
    let (bind, advertise) = micro::listen_address(address);
    let mut service = web::Service::new(OPS_NAME, router)
        .with_registry(registry)
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_address(bind)
        .with_shutdown_timeout(shutdown_timeout);
    if let Some(advertise) = advertise {
        service = service.with_advertise(advertise);
    }
    service
}
