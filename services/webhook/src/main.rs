//! The webhook service binary: fans transfer events out into deliveries and
//! sends them, with retries and signatures, and serves its gRPC API.

use std::{collections::BTreeMap, error::Error, sync::Arc};

use payments_shared::{
    db::migrations,
    events::transfer as transfer_events,
    platform::{
        authn::{self, Verifier},
        config::Env,
        debug,
        errors::AppError,
        health::{self, Check, Probes},
        http, metrics, micro, mtls, nats, postgres, runtime,
        telemetry::{self, Options},
    },
};
use tokio::sync::watch;
use webhook::{
    self, config,
    domain::{FanOut, Service, Worker, new_client},
    server,
};

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("webhook: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut env = Env::from_env();
    let config = match config::load(&mut env) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("webhook: {error}");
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
        let version = migrations::run(&pool, webhook::MIGRATIONS).await?;
        tracing::info!(schema_version = version, "database migrated");
        pool.close().await;
        telemetry.shutdown().await;
        return Ok(());
    }

    let public_key = authn::read_public_key_file(&config.public_key_file)?;
    let verifier = Verifier::from_public_key(&public_key)?;
    tracing::info!(kid = verifier.key_id(), "auth public key loaded");

    let credentials = mtls::Config::load(&config.tls_dir)?;
    let server_config = credentials.server_config()?;
    let micro_config = micro::config()?;
    let registry = micro::registry(&micro_config)?;

    let production = config.env == "production";
    let mut worker = Worker::new(pool.clone(), new_client(production));
    worker.schedule = config.retry_schedule.clone();
    let worker = Arc::new(worker);
    let wake = worker.wake_callback();
    let service = Service::new(pool.clone(), production, wake.clone());

    let nats_client = nats::connect(&config.nats_url, server::NAME).await?;
    let jetstream = async_nats::jetstream::new(nats_client.clone());

    let fanout = FanOut::new(pool.clone(), wake);
    let consumer = fanout
        .consume(&jetstream, transfer_events::STREAM, &["transfer.events.>"])
        .await?;

    let nats_check: Check = {
        let client = nats_client.clone();
        Arc::new(move || {
            let client = client.clone();
            Box::pin(async move { client.flush().await.map_err(|error| error.to_string()) })
        })
    };
    let probes = Probes::new(BTreeMap::from([
        ("postgres".to_owned(), health::postgres_check(pool.clone())),
        ("nats".to_owned(), nats_check),
    ]));
    let router = metrics::instrument(http::observability(
        probes
            .clone()
            .router()
            .merge(metrics::router())
            .merge(mtls::allow_router(
                debug::router(server::NAME, env!("CARGO_PKG_VERSION")),
                &["ops"],
            )),
    ));

    let rpc = server::rpc(
        &micro_config,
        &config.grpc_addr,
        registry.clone(),
        micro::grpc_server_transport(Some(&credentials)),
        service,
        verifier,
    )?;
    rpc.start()
        .await
        .map_err(|error| AppError::internal(error).context("webhook rpc start"))?;
    tracing::info!(
        addr = %rpc.server().address().unwrap_or_default(),
        "grpc server listening"
    );

    let (stop_tx, stop_rx) = watch::channel(false);
    let worker_task = tokio::spawn({
        let worker = worker.clone();
        let stop = stop_rx.clone();
        async move {
            worker.run_until(runtime::wait_for_shutdown(stop)).await;
        }
    });

    let internal_addr = config.internal_addr.clone();
    let internal_router = router.clone();
    let shutdown_timeout = config.shutdown_timeout;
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

    let ops = server::ops(&config.http_addr, router, registry, shutdown_timeout);
    ops.start()
        .await
        .map_err(|error| AppError::internal(error).context("webhook ops start"))?;
    tracing::info!(addr = %ops.address().unwrap_or_default(), "listening");

    runtime::shutdown_signal().await;
    tracing::info!("shutting down gracefully");
    probes.drain(config.drain_delay).await;
    let _ = stop_tx.send(true);
    ops.stop()
        .await
        .map_err(|error| AppError::internal(error).context("webhook ops stop"))?;
    tracing::info!("http server stopped");

    let _ = internal_task.await;
    consumer.drain().await;
    let _ = worker_task.await;
    rpc.stop()
        .await
        .map_err(|error| AppError::internal(error).context("webhook rpc stop"))?;
    tracing::info!("consumer, worker, grpc and internal servers stopped");

    let _ = nats_client.flush().await;
    pool.close().await;
    tracing::info!("nats and database pool closed");

    telemetry.shutdown().await;
    Ok(())
}
