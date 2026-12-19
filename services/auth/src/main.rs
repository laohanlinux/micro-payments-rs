//! The auth service binary.

use std::{collections::BTreeMap, error::Error};

use micro_payments_rs::{
    auth,
    db::migrations,
    platform::{
        authn::Verifier,
        config::Env,
        health::{self, Probes},
        http, metrics, micro, mtls, postgres, runtime,
        telemetry::{self, Options},
    },
};
use tokio::sync::watch;

const SERVICE: &str = "auth";

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("auth: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut env = Env::from_env();
    let config = match auth::config::load(&mut env) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("auth: {error}");
            std::process::exit(2);
        }
    };

    if runtime::flag_enabled("--healthcheck") {
        if let Err(error) = health::probe(&config.http_addr).await {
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

    let pool = postgres::connect(&config.database_url, config.db_max_conns).await?;
    tracing::info!(max_conns = config.db_max_conns, "connected to postgres");
    metrics::register_postgres_metrics("main", pool.clone());

    if runtime::flag_enabled("--migrate") {
        let version = migrations::run(&pool, auth::MIGRATIONS).await?;
        tracing::info!(schema_version = version, "database migrated");
        pool.close().await;
        telemetry.shutdown().await;
        return Ok(());
    }

    let pem = std::fs::read(&config.private_key_file)?;
    let signer = auth::Signer::from_pem(&pem, config.access_ttl)?;
    let verifier = Verifier::from_public_key(signer.public_key())?;
    tracing::info!(kid = verifier.key_id(), "signing key loaded");

    let credentials = mtls::Config::load(&config.tls_dir)?;
    let server_config = credentials.server_config()?;

    let micro_config = micro::config()?;
    let registry = micro::registry(&micro_config)?;
    let service = auth::Service::new(pool.clone(), signer, config.refresh_ttl).await?;
    let probes = Probes::new(BTreeMap::from([(
        "postgres".to_owned(),
        health::postgres_check(pool.clone()),
    )]));
    let router = metrics::instrument(http::observability(
        auth::http::router(service.clone(), verifier)
            .merge(probes.clone().router())
            .merge(metrics::router()),
    ));

    // rust-micro gRPC server for internal callers, over mTLS.
    let rpc = micro::grpc_service(
        &micro_config,
        SERVICE,
        env!("CARGO_PKG_VERSION"),
        &micro_config.server_address,
        registry.clone(),
        micro::grpc_server_transport(Some(&credentials)),
        vec![
            micro::context_wrapper(),
            mtls::grpc_authorizer(&[("Auth", &["notification"])]),
        ],
    )?;
    auth::rpc::register(rpc.server(), service)?;
    rpc.start().await.map_err(|error| {
        micro_payments_rs::platform::errors::AppError::internal(error).context("auth rpc start")
    })?;
    tracing::info!(
        addr = %rpc.server().address().unwrap_or_default(),
        "rpc server listening"
    );

    let (stop_tx, stop_rx) = watch::channel(false);
    let internal_addr = config.internal_addr.clone();
    let internal_router = router.clone();
    let shutdown_timeout = config.shutdown_timeout;
    let internal_task = tokio::spawn(async move {
        if let Err(error) = runtime::serve_tls(
            &internal_addr,
            internal_router,
            server_config,
            shutdown_timeout,
            runtime::wait_for_shutdown(stop_rx),
        )
        .await
        {
            tracing::error!(%error, "internal server failed");
        }
    });

    let web = micro::web_service(
        "auth-web",
        env!("CARGO_PKG_VERSION"),
        &config.http_addr,
        router,
        registry,
    )
    .with_shutdown_timeout(shutdown_timeout);
    web.start().await.map_err(|error| {
        micro_payments_rs::platform::errors::AppError::internal(error).context("auth web start")
    })?;
    tracing::info!(addr = %web.address().unwrap_or_default(), "listening");

    runtime::shutdown_signal().await;
    tracing::info!("shutting down gracefully");
    probes.drain(config.drain_delay).await;
    let _ = stop_tx.send(true);
    let _ = internal_task.await;
    web.stop().await.map_err(|error| {
        micro_payments_rs::platform::errors::AppError::internal(error).context("auth web stop")
    })?;
    rpc.stop().await.map_err(|error| {
        micro_payments_rs::platform::errors::AppError::internal(error).context("auth rpc stop")
    })?;
    tracing::info!("server stopped");

    pool.close().await;
    tracing::info!("database pool closed");
    telemetry.shutdown().await;
    Ok(())
}
