//! The transfer rust-micro services: `TransferService` over mTLS gRPC for the
//! gateway and the risk review tool, plus the `transfer-ops` HTTP listener.

use std::{sync::Arc, time::Duration};

use axum::Router;
use payments_shared::platform::{authn::Verifier, errors::AppError, micro, mtls};
use rust_micro::{
    cmd::Config, registry::Registry, service::Service as MicroService, transport::Transport, web,
};

use crate::{domain::Service, handler::transfer_service};

/// Canonical rust-micro service name.
pub const NAME: &str = "transfer";

/// Ops HTTP listener name.
pub const OPS_NAME: &str = "transfer-ops";

/// Who may call each `TransferService` endpoint over mTLS; full endpoint rules
/// win over the `TransferService` prefix rule.
pub fn authorizer_rules() -> Vec<(&'static str, &'static [&'static str])> {
    vec![
        ("TransferService.ListReviewTransfers", &["admin"]),
        ("TransferService.ListTransfers", &["admin"]),
        ("TransferService.GetReviewTransferDetail", &["admin"]),
        ("TransferService.ListAuditLog", &["admin"]),
        ("TransferService.ApproveTransfer", &["admin", "ops"]),
        ("TransferService.RejectTransfer", &["admin", "ops"]),
        ("TransferService", &["gateway"]),
    ]
}

/// Builds the mTLS gRPC service that exposes `TransferService`.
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
    let authorizer = mtls::grpc_authorizer(&authorizer_rules());
    let rpc = MicroService::builder()
        .name(NAME)
        .version(env!("CARGO_PKG_VERSION"))
        .handle_signal(false)
        .registry(registry)
        .transport(transport)
        .from_config(rpc_config)
        .wrap_handler(authorizer)
        .build()
        .map_err(|error| AppError::internal(error).context("transfer rpc service"))?;
    transfer_service::register(rpc.server(), service, verifier)
        .map_err(|error| AppError::internal(error).context("transfer rpc handlers"))?;
    Ok(rpc)
}

/// Builds the HTTP listener registered as `transfer-ops`.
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
