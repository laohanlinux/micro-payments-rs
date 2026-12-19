//! The auth rust-micro service: `Auth.GetUser` over mTLS gRPC and the
//! `auth-web` public HTTP listener.

use std::{sync::Arc, time::Duration};

use axum::Router;
use micro_payments_rs::{
    auth,
    platform::{errors::AppError, micro, mtls},
};
use rust_micro::{
    cmd::Config, registry::Registry, service::Service as MicroService, transport::Transport, web,
};

/// Canonical rust-micro service name.
pub const NAME: &str = "auth";

/// Public HTTP listener name.
pub const WEB_NAME: &str = "auth-web";

/// Builds the mTLS gRPC service that exposes `Auth.GetUser`.
///
/// # Errors
/// Fails when the service cannot be built or the endpoint cannot be registered.
pub fn rpc(
    config: &Config,
    registry: Arc<dyn Registry>,
    transport: Arc<dyn Transport>,
    service: auth::Service,
) -> Result<MicroService, AppError> {
    let mut rpc_config = config.clone();
    rpc_config.server_address = micro::listen_address(&rpc_config.server_address).0;
    rpc_config.transport = "grpc".to_owned();
    let rpc = MicroService::builder()
        .name(NAME)
        .version(env!("CARGO_PKG_VERSION"))
        .handle_signal(false)
        .registry(registry)
        .transport(transport)
        .from_config(rpc_config)
        .wrap_handler(micro::context_wrapper())
        .wrap_handler(mtls::grpc_authorizer(&[("Auth", &["notification"])]))
        .build()
        .map_err(|error| AppError::internal(error).context("auth rpc service"))?;
    auth::rpc::register(rpc.server(), service)
        .map_err(|error| AppError::internal(error).context("auth rpc handlers"))?;
    Ok(rpc)
}

/// Builds the HTTP listener registered as `auth-web`.
pub fn web(
    address: &str,
    router: Router,
    registry: Arc<dyn Registry>,
    shutdown_timeout: Duration,
) -> web::Service {
    let (bind, advertise) = micro::listen_address(address);
    let mut service = web::Service::new(WEB_NAME, router)
        .with_registry(registry)
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_address(bind)
        .with_shutdown_timeout(shutdown_timeout);
    if let Some(advertise) = advertise {
        service = service.with_advertise(advertise);
    }
    service
}
