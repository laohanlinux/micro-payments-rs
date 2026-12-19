//! The wallet rust-micro services: `WalletService` and `HoldService` over mTLS
//! gRPC plus the `wallet-ops` HTTP listener.

use std::{sync::Arc, time::Duration};

use axum::Router;
use micro_payments_rs::platform::{
    authn::Verifier, errors::AppError, idempotency::Store as KeyStore, micro, mtls,
};
use rust_micro::{
    cmd::Config, registry::Registry, service::Service as MicroService, transport::Transport, web,
};

use crate::{
    domain::Service as WalletApi,
    handler::{hold_service, wallet_service},
};

/// Canonical rust-micro service name.
pub const NAME: &str = "wallet";

/// Ops HTTP listener name.
pub const OPS_NAME: &str = "wallet-ops";

/// Builds the mTLS gRPC service that exposes `WalletService` and `HoldService`.
///
/// # Errors
/// Fails when the service cannot be built or the endpoints cannot be registered.
pub fn rpc(
    config: &Config,
    address: &str,
    registry: Arc<dyn Registry>,
    transport: Arc<dyn Transport>,
    service: WalletApi,
    keys: KeyStore,
    verifier: Verifier,
) -> Result<MicroService, AppError> {
    let mut rpc_config = config.clone();
    rpc_config.server_address = micro::listen_address(address).0;
    rpc_config.transport = "grpc".to_owned();
    let authorizer = mtls::grpc_authorizer(&[
        ("WalletService", &["gateway"]),
        ("HoldService", &["transfer"]),
    ]);
    let rpc = MicroService::builder()
        .name(NAME)
        .version(env!("CARGO_PKG_VERSION"))
        .handle_signal(false)
        .registry(registry)
        .transport(transport)
        .from_config(rpc_config)
        .wrap_handler(authorizer)
        .build()
        .map_err(|error| AppError::internal(error).context("wallet rpc service"))?;
    wallet_service::register(rpc.server(), service.clone(), keys, verifier)
        .map_err(|error| AppError::internal(error).context("wallet rpc handlers"))?;
    hold_service::register(rpc.server(), service)
        .map_err(|error| AppError::internal(error).context("hold rpc handlers"))?;
    Ok(rpc)
}

/// Builds the HTTP listener registered as `wallet-ops`.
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
