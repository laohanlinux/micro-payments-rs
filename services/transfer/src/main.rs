//! The transfer service binary: the saga orchestrator, the outbox relay, and
//! the gRPC API for the gateway and review tool.

use std::{collections::BTreeMap, error::Error, sync::Arc, time::Duration};

use micro_payments_rs::{
    db::migrations,
    events,
    money::provider::dev_rates,
    platform::{
        authn::{self, Verifier},
        config::Env,
        debug,
        errors::AppError,
        health::{self, Probes},
        http, metrics, micro, mtls, nats,
        outbox::Relay,
        postgres, redis, runtime,
        telemetry::{self, Options},
    },
    proto::generated::services::HoldServiceClient,
};
use tokio::sync::watch;
use transfer::{
    self, config,
    domain::{
        Engine, HoldServiceWallet, Orchestrator, RiskScreener, Service, Store, Velocity, Wallet,
        WalletInfo, risk,
    },
    server,
};

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("transfer: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut env = Env::from_env();
    let config = match config::load(&mut env) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("transfer: {error}");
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
    metrics::register_outbox_metrics(pool.clone());

    if runtime::flag_enabled("--migrate") {
        let version = migrations::run(&pool, transfer::MIGRATIONS).await?;
        tracing::info!(schema_version = version, "database migrated");
        pool.close().await;
        telemetry.shutdown().await;
        return Ok(());
    }

    let nats_client = nats::connect(&config.nats_url, server::NAME).await?;
    let jetstream = async_nats::jetstream::new(nats_client.clone());
    nats::ensure_stream(
        &jetstream,
        events::transfer::stream_config(usize::try_from(config.nats_replicas).unwrap_or(1)),
    )
    .await?;

    let public_key = authn::read_public_key_file(&config.public_key_file)?;
    let verifier = Verifier::from_public_key(&public_key)?;
    tracing::info!(kid = verifier.key_id(), "auth public key loaded");

    let credentials = mtls::Config::load(&config.tls_dir)?;
    let server_config = credentials.server_config()?;
    let micro_config = micro::config()?;
    let registry = micro::registry(&micro_config)?;
    let client_registry = Arc::new(micro::FallbackRegistry::new(
        registry.clone(),
        [("wallet".to_owned(), config.wallet_addr.clone())],
    ));
    let micro_client = micro::grpc_client(
        &micro_config,
        client_registry,
        micro::grpc_client_transport(Some(&credentials), Some("wallet")),
        Duration::from_secs(3),
    );
    let hold = Arc::new(HoldServiceWallet::new(HoldServiceClient::new(
        micro_client,
        "wallet",
    )));
    let wallet: Arc<dyn Wallet> = hold.clone();
    let wallet_info: Arc<dyn WalletInfo> = hold;

    // Redis is only a counter store. Without it, transfers go to review.
    let redis_manager = redis::connection_manager(&config.redis_url)?;
    let velocity = Velocity::new(
        redis_manager,
        config.risk.count_window,
        config.risk.amount_window,
    );

    let rates = Arc::new(dev_rates(&config.env)?);
    let mut store = Store::new(pool.clone());
    store.review_timeout = config.review_timeout;
    let engine = Engine::new(risk::rules(config.risk.clone()));
    let screener = Arc::new(RiskScreener::new(
        engine,
        Some(velocity),
        Some(wallet_info.clone()),
        Some(store.clone()),
        rates,
    ));
    let orchestrator = Arc::new(Orchestrator::new(store.clone(), wallet, screener));
    let wake = orchestrator.wake_callback();
    let service = Service::new(store, wake).with_wallet(wallet_info);

    let probes = Probes::new(BTreeMap::from([(
        "postgres".to_owned(),
        health::postgres_check(pool.clone()),
    )]));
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

    // rust-micro gRPC server for the gateway and the review tool, over mTLS.
    // Only the gateway may call the public API, and only ops may review.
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
        .map_err(|error| AppError::internal(error).context("transfer rpc start"))?;
    tracing::info!(
        addr = %rpc.server().address().unwrap_or_default(),
        "grpc server listening"
    );

    let (stop_tx, stop_rx) = watch::channel(false);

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

    let orchestrator_task = tokio::spawn({
        let orchestrator = orchestrator.clone();
        let stop = stop_rx.clone();
        async move {
            orchestrator
                .run_until(runtime::wait_for_shutdown(stop))
                .await;
        }
    });
    let relay = Relay::new(pool.clone(), jetstream.clone());
    let relay_task = tokio::spawn({
        let stop = stop_rx.clone();
        async move {
            relay.run_until(runtime::wait_for_shutdown(stop)).await;
        }
    });

    let ops = server::ops(&config.http_addr, router, registry, shutdown_timeout);
    ops.start()
        .await
        .map_err(|error| AppError::internal(error).context("transfer ops start"))?;
    tracing::info!(addr = %ops.address().unwrap_or_default(), "listening");

    runtime::shutdown_signal().await;
    tracing::info!("shutting down gracefully");
    probes.drain(config.drain_delay).await;
    let _ = stop_tx.send(true);
    ops.stop()
        .await
        .map_err(|error| AppError::internal(error).context("transfer ops stop"))?;
    tracing::info!("http server stopped");

    let _ = internal_task.await;
    let _ = orchestrator_task.await;
    let _ = relay_task.await;
    rpc.stop()
        .await
        .map_err(|error| AppError::internal(error).context("transfer rpc stop"))?;
    tracing::info!("orchestrator, outbox relay, grpc and internal servers stopped");

    let _ = nats_client.flush().await;
    pool.close().await;
    tracing::info!("nats and database pool closed");

    telemetry.shutdown().await;
    Ok(())
}
