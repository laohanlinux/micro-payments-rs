//! The admin service binary: browser admin API and static frontend hosting.

use std::{collections::BTreeMap, error::Error, path::PathBuf, sync::Arc, time::Duration};

use admin::{AdminConfig, config, server};
use payments_shared::{
    platform::{
        authn::{self, Verifier},
        config::Env,
        errors::AppError,
        health::{self, Probes},
        metrics, micro, mtls, runtime,
        telemetry::{self, Options},
    },
    proto::generated::services::{AuthServiceClient, TransferServiceClient},
};

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("admin: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut env = Env::from_env();
    let config = match config::load(&mut env) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("admin: {error}");
            std::process::exit(2);
        }
    };

    if runtime::flag_enabled("--healthcheck") {
        if let Err(error) = health::probe(&config.metrics_addr).await {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }

    runtime::init_logging(config.log_level, config.log_format);
    tracing::info!(env = %config.env, "starting");
    let telemetry = telemetry::setup(Options {
        service: server::NAME.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        env: config.env.clone(),
    })?;

    let public_key = authn::read_public_key_file(&config.public_key_file)?;
    let verifier = Verifier::from_public_key(&public_key)?;
    tracing::info!(kid = verifier.key_id(), "auth public key loaded");

    let credentials = mtls::Config::load(&config.tls_dir)?;
    let micro_config = micro::config()?;
    let registry = micro::registry(&micro_config)?;
    let client_registry = Arc::new(micro::FallbackRegistry::new(
        registry.clone(),
        [
            ("auth".to_owned(), config.auth_addr.clone()),
            ("transfer".to_owned(), config.transfer_addr.clone()),
        ],
    ));
    let auth_client = AuthServiceClient::new(
        micro::grpc_client(
            &micro_config,
            client_registry.clone(),
            micro::grpc_client_transport(Some(&credentials), Some("auth")),
            Duration::from_secs(5),
        ),
        "auth",
    );
    let transfer_client = TransferServiceClient::new(
        micro::grpc_client(
            &micro_config,
            client_registry,
            micro::grpc_client_transport(Some(&credentials), Some("transfer")),
            Duration::from_secs(5),
        ),
        "transfer",
    );

    let probes = Probes::new(BTreeMap::from([
        (
            "auth".to_owned(),
            admin::health::auth_check(auth_client.clone()),
        ),
        (
            "transfer".to_owned(),
            admin::health::transfer_check(transfer_client.clone()),
        ),
    ]));
    let router = metrics::instrument(admin::new(AdminConfig {
        auth: Some(auth_client),
        transfer: Some(transfer_client),
        verifier: Some(verifier),
        public_origin: config.public_origin.clone(),
        cookie_secure: config.cookie_secure,
        trust_proxy: config.trust_proxy,
        login_limit: config.login_limit,
        web_dir: PathBuf::from(&config.web_dir),
    }));

    let ops_router = probes.clone().router().merge(metrics::router());
    let shutdown_timeout = config.shutdown_timeout;
    let ops_web = server::web(
        server::OPS_NAME,
        &config.metrics_addr,
        ops_router,
        registry.clone(),
        shutdown_timeout,
    );
    ops_web
        .start()
        .await
        .map_err(|error| AppError::internal(error).context("admin ops start"))?;
    tracing::info!(addr = %ops_web.address().unwrap_or_default(), "metrics server listening");

    let web = server::web(
        server::NAME,
        &config.http_addr,
        router,
        registry,
        shutdown_timeout,
    );
    web.start()
        .await
        .map_err(|error| AppError::internal(error).context("admin web start"))?;
    tracing::info!(addr = %web.address().unwrap_or_default(), "listening");

    runtime::shutdown_signal().await;
    tracing::info!("shutting down gracefully");
    probes.drain(config.drain_delay).await;
    web.stop()
        .await
        .map_err(|error| AppError::internal(error).context("admin web stop"))?;
    ops_web
        .stop()
        .await
        .map_err(|error| AppError::internal(error).context("admin ops stop"))?;
    tracing::info!("server stopped");

    telemetry.shutdown().await;
    Ok(())
}
