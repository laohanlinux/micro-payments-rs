//! The notification service's HTTP listener for probes and metrics.

use std::{sync::Arc, time::Duration};

use axum::Router;
use micro_payments_rs::platform::micro;
use rust_micro::{registry::Registry, web};

/// Canonical rust-micro service name.
pub const NAME: &str = "notification";

/// Builds the HTTP listener registered as `notification`.
pub fn web(
    address: &str,
    router: Router,
    registry: Arc<dyn Registry>,
    shutdown_timeout: Duration,
) -> web::Service {
    let (bind, advertise) = micro::listen_address(address);
    let mut service = web::Service::new(NAME, router)
        .with_registry(registry)
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_address(bind)
        .with_shutdown_timeout(shutdown_timeout);
    if let Some(advertise) = advertise {
        service = service.with_advertise(advertise);
    }
    service
}
