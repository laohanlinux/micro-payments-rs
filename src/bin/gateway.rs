//! The gateway binary: the public HTTP API, with auth, rate limits, CORS, and
//! the ops listener for probes, metrics, and debug endpoints.

use std::{collections::BTreeMap, error::Error, time::Duration};

use micro_payments_rs::{
    gateway::{self, GatewayConfig},
    platform::{
        authn::{self, Verifier},
        config::Env,
        debug,
        health::{self, Probes},
        metrics, mtls, redis, runtime,
        telemetry::{self, Options},
    },
    wallet::grpc::WalletServiceClient,
};
use tokio::sync::watch;

const SERVICE: &str = "gateway";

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
        service: SERVICE.to_owned(),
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

    let micro =
        runtime::micro_client_tls(&config.wallet_addr, Duration::from_secs(5), &credentials)?;
    let wallet_client = WalletServiceClient::new(micro, "wallet");

    let router = metrics::instrument(gateway::new(GatewayConfig {
        auth_url: Some(config.auth_url.clone()),
        transfers: Some(config.transfer_url.clone()),
        webhooks: Some(config.webhook_url.clone()),
        wallet_api: Some(config.wallet_url.clone()),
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
            debug::router(SERVICE, env!("CARGO_PKG_VERSION")),
            &["ops"],
        ));

    let (stop_tx, stop_rx) = watch::channel(false);
    let shutdown_timeout = config.shutdown_timeout;
    let metrics_addr = config.metrics_addr.clone();
    let ops_plain_router = ops_router.clone();
    let ops_stop = stop_rx.clone();
    let ops_task = tokio::spawn(async move {
        if let Err(error) = runtime::serve(
            &metrics_addr,
            ops_plain_router,
            shutdown_timeout,
            runtime::wait_for_shutdown(ops_stop),
        )
        .await
        {
            tracing::error!(%error, "metrics server failed");
        }
    });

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

    let http_addr = config.http_addr.clone();
    let drain_delay = config.drain_delay;
    let drain_probes = probes.clone();
    let serve_stop = stop_tx.clone();
    let serve_result = runtime::serve(&http_addr, router, shutdown_timeout, async move {
        runtime::shutdown_signal().await;
        tracing::info!("shutting down gracefully");
        drain_probes.drain(drain_delay).await;
        let _ = serve_stop.send(true);
    })
    .await;
    let _ = stop_tx.send(true);
    let _ = ops_task.await;
    let _ = internal_task.await;
    tracing::info!("server stopped");

    telemetry.shutdown().await;
    serve_result?;
    Ok(())
}
