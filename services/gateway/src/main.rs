//! The gateway binary: the public HTTP API, with auth, rate limits, CORS, and
//! the ops listener for probes, metrics, and debug endpoints.

mod service;

use std::{collections::BTreeMap, error::Error, sync::Arc, time::Duration};

use micro_payments_rs::{
    gateway::{self, GatewayConfig},
    platform::{
        authn::{self, Verifier},
        config::Env,
        debug,
        errors::AppError,
        health::{self, Probes},
        metrics, micro, mtls, redis, runtime,
        telemetry::{self, Options},
    },
    proto::generated::services::{
        AuthServiceClient, TransferServiceClient, WalletServiceClient, WebhookServiceClient,
    },
};
use tokio::sync::watch;

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("gateway: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut env = Env::from_env();
    let config = match gateway::config::load(&mut env) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("gateway: {error}");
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
        service: service::NAME.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        env: config.env.clone(),
    })?;

    let public_key = authn::read_public_key_file(&config.public_key_file)?;
    let verifier = Verifier::from_public_key(&public_key)?;
    tracing::info!(kid = verifier.key_id(), "auth public key loaded");

    let credentials = mtls::Config::load(&config.tls_dir)?;
    let server_config = credentials.server_config()?;

    // Redis only holds rate limits. If it is down, limits fail open.
    let redis_manager = redis::connection_manager(&config.redis_url)?;
    let micro_config = micro::config()?;
    let registry = micro::registry(&micro_config)?;
    let client_registry = Arc::new(micro::FallbackRegistry::new(
        registry.clone(),
        [
            ("wallet".to_owned(), config.wallet_addr.clone()),
            ("auth".to_owned(), config.auth_addr.clone()),
            ("transfer".to_owned(), config.transfer_addr.clone()),
            ("webhook".to_owned(), config.webhook_addr.clone()),
        ],
    ));
    let wallet_client = WalletServiceClient::new(
        micro::grpc_client(
            &micro_config,
            client_registry.clone(),
            micro::grpc_client_transport(Some(&credentials), Some("wallet")),
            Duration::from_secs(5),
        ),
        "wallet",
    );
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
            client_registry.clone(),
            micro::grpc_client_transport(Some(&credentials), Some("transfer")),
            Duration::from_secs(5),
        ),
        "transfer",
    );
    let webhook_client = WebhookServiceClient::new(
        micro::grpc_client(
            &micro_config,
            client_registry,
            micro::grpc_client_transport(Some(&credentials), Some("webhook")),
            Duration::from_secs(5),
        ),
        "webhook",
    );

    let router = metrics::instrument(gateway::new(GatewayConfig {
        auth: Some(auth_client),
        transfer: Some(transfer_client),
        webhook: Some(webhook_client),
        wallet: Some(wallet_client),
        verifier: Some(verifier),
        redis: Some(redis_manager),
        ip_limit: config.ip_limit,
        user_limit: config.user_limit,
        origins: config.origins.clone(),
        trust_proxy: config.trust_proxy,
    }));

    // Probes, metrics, and the debug endpoints live on the ops port and the
    // mTLS internal port, away from the internet-facing listener. They check
    // nothing behind the gateway: its job is to stay up.
    let probes = Probes::new(BTreeMap::new());
    let ops_router = probes
        .clone()
        .router()
        .merge(metrics::router())
        .merge(mtls::allow_router(
            debug::router(service::NAME, env!("CARGO_PKG_VERSION")),
            &["ops"],
        ));

    let (stop_tx, stop_rx) = watch::channel(false);
    let shutdown_timeout = config.shutdown_timeout;
    let ops_web = service::web(
        service::OPS_NAME,
        &config.metrics_addr,
        ops_router.clone(),
        registry.clone(),
        shutdown_timeout,
    );
    ops_web
        .start()
        .await
        .map_err(|error| AppError::internal(error).context("gateway ops start"))?;
    tracing::info!(addr = %ops_web.address().unwrap_or_default(), "metrics server listening");

    let internal_addr = config.internal_addr.clone();
    let internal_router = ops_router;
    let internal_stop = stop_rx.clone();
    let internal_task = tokio::spawn(async move {
        if let Err(error) = runtime::serve_tls(
            &internal_addr,
            internal_router,
            server_config,
            shutdown_timeout,
            runtime::wait_for_shutdown(internal_stop),
        )
        .await
        {
            tracing::error!(%error, "internal server failed");
        }
    });

    let web = service::web(
        service::NAME,
        &config.http_addr,
        router,
        registry,
        shutdown_timeout,
    );
    web.start()
        .await
        .map_err(|error| AppError::internal(error).context("gateway web start"))?;
    tracing::info!(addr = %web.address().unwrap_or_default(), "listening");

    runtime::shutdown_signal().await;
    tracing::info!("shutting down gracefully");
    probes.drain(config.drain_delay).await;
    let _ = stop_tx.send(true);
    web.stop()
        .await
        .map_err(|error| AppError::internal(error).context("gateway web stop"))?;
    ops_web
        .stop()
        .await
        .map_err(|error| AppError::internal(error).context("gateway ops stop"))?;
    let _ = internal_task.await;
    tracing::info!("server stopped");

    telemetry.shutdown().await;
    Ok(())
}
