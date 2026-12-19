//! The gateway rust-micro services: the public `gateway` HTTP listener and the
//! `gateway-ops` probes/metrics listener.

use std::{sync::Arc, time::Duration};

use axum::Router;
use micro_payments_rs::platform::micro;
use rust_micro::{registry::Registry, web};

/// Public API listener name.
pub const NAME: &str = "gateway";

/// Ops listener name.
pub const OPS_NAME: &str = "gateway-ops";

/// Builds an HTTP listener registered under `name`.
pub fn web(
    name: &str,
    address: &str,
    router: Router,
    registry: Arc<dyn Registry>,
    shutdown_timeout: Duration,
) -> web::Service {
    let (bind, advertise) = micro::listen_address(address);
    let mut service = web::Service::new(name, router)
        .with_registry(registry)
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_address(bind)
        .with_shutdown_timeout(shutdown_timeout);
    if let Some(advertise) = advertise {
        service = service.with_advertise(advertise);
    }
    service
}
