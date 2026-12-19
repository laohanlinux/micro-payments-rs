//! The auth service binary.

use std::{collections::BTreeMap, error::Error};

use auth::{
    config,
    domain::{Service, tokens::Signer},
    server,
};
use payments_shared::{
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

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("auth: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    if let Some(parsed) = auth::cli::parse_set_roles(std::env::args().skip(1)) {
        let args = match parsed {
            Ok(args) => args,
            Err(error) => {
                eprintln!("auth: {error}");
                std::process::exit(2);
            }
        };
        let database_url = std::env::var("AUTH_DATABASE_URL")
            .map_err(|_| std::io::Error::other("AUTH_DATABASE_URL is required for --set-roles"))?;
        let pool = postgres::connect(&database_url, 2).await?;
        let updated =
            auth::domain::service::set_roles_by_email(&pool, &args.email, &args.roles).await?;
        println!(
            "{} {} {}",
            updated.id,
            updated.email,
            updated.roles.join(",")
        );
        pool.close().await;
        return Ok(());
    }
    let mut env = Env::from_env();
    let config = match config::load(&mut env) {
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
        service: server::NAME.to_owned(),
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
    let signer = Signer::from_pem(&pem, config.access_ttl)?;
    let verifier = Verifier::from_public_key(signer.public_key())?;
    tracing::info!(kid = verifier.key_id(), "signing key loaded");

    let credentials = mtls::Config::load(&config.tls_dir)?;
    let server_config = credentials.server_config()?;

    let micro_config = micro::config()?;
    let registry = micro::registry(&micro_config)?;
    let service = Service::new(pool.clone(), signer, config.refresh_ttl).await?;
    let probes = Probes::new(BTreeMap::from([(
        "postgres".to_owned(),
        health::postgres_check(pool.clone()),
    )]));
    let router = metrics::instrument(http::observability(
        probes.clone().router().merge(metrics::router()),
    ));

    // rust-micro gRPC server for the gateway and notification, over mTLS.
    let rpc = server::rpc(
        &micro_config,
        &config.grpc_addr,
        registry.clone(),
        micro::grpc_server_transport(Some(&credentials)),
        service,
        verifier,
    )?;
    rpc.start().await.map_err(|error| {
        payments_shared::platform::errors::AppError::internal(error).context("auth rpc start")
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

    let ops = server::ops(&config.http_addr, router, registry, shutdown_timeout);
    ops.start().await.map_err(|error| {
        payments_shared::platform::errors::AppError::internal(error).context("auth ops start")
    })?;
    tracing::info!(addr = %ops.address().unwrap_or_default(), "listening");

    runtime::shutdown_signal().await;
    tracing::info!("shutting down gracefully");
    probes.drain(config.drain_delay).await;
    let _ = stop_tx.send(true);
    let _ = internal_task.await;
    ops.stop().await.map_err(|error| {
        payments_shared::platform::errors::AppError::internal(error).context("auth ops stop")
    })?;
    rpc.stop().await.map_err(|error| {
        payments_shared::platform::errors::AppError::internal(error).context("auth rpc stop")
    })?;
    tracing::info!("server stopped");

    pool.close().await;
    tracing::info!("database pool closed");
    telemetry.shutdown().await;
    Ok(())
}
