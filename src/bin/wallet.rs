//! The wallet service binary: HTTP, rust-micro gRPC, the outbox relay, and
//! the leader-elected reconciliation job.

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
        http,
        idempotency::Store as KeyStore,
        jobs::{Elector, Runner},
        metrics, micro, mtls, nats,
        outbox::Relay,
        postgres, redis, runtime,
        telemetry::{self, Options},
    },
    wallet::{self, Service, Store},
};
use tokio::sync::watch;

const SERVICE: &str = "wallet";

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("wallet: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut env = Env::from_env();
    let config = match wallet::config::load(&mut env) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("wallet: {error}");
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
    metrics::register_outbox_metrics(pool.clone());

    if runtime::flag_enabled("--migrate") {
        let version = migrations::run(&pool, wallet::MIGRATIONS).await?;
        tracing::info!(schema_version = version, "database migrated");
        pool.close().await;
        telemetry.shutdown().await;
        return Ok(());
    }

    let reports = postgres::connect(&config.database_url, config.db_report_conns).await?;
    tracing::info!(
        max_conns = config.db_report_conns,
        "connected to reports pool"
    );
    metrics::register_postgres_metrics("reports", reports.clone());
    metrics::register_reconcile_metrics(pool.clone());

    let nats_client = nats::connect(&config.nats_url, SERVICE).await?;
    let jetstream = async_nats::jetstream::new(nats_client.clone());
    nats::ensure_stream(
        &jetstream,
        events::wallet::stream_config(usize::try_from(config.nats_replicas).unwrap_or(1)),
    )
    .await?;

    let public_key = authn::read_public_key_file(&config.public_key_file)?;
    let verifier = Verifier::from_public_key(&public_key)?;
    tracing::info!(kid = verifier.key_id(), "auth public key loaded");

    let credentials = mtls::Config::load(&config.tls_dir)?;
    let server_config = credentials.server_config()?;
    let micro_config = micro::config()?;
    let registry = micro::registry(&micro_config)?;

    let rates = Arc::new(dev_rates(&config.env)?);
    let store = Store::new(pool.clone()).reports_on(reports.clone());
    let service =
        Service::new(store.clone()).with_fx(rates, config.fx_quote_ttl, config.fx_fee_bps);
    // Redis is only a cache in front of Postgres for idempotency responses.
    // If it is down, we start anyway, and use it as soon as it is back.
    let redis_manager = redis::connection_manager(&config.redis_url)?;
    let mut ping = redis_manager.clone();
    match tokio::time::timeout(
        Duration::from_millis(500),
        ::redis::cmd("PING").query_async::<String>(&mut ping),
    )
    .await
    {
        Ok(Ok(_)) => tracing::info!("connected to redis"),
        Ok(Err(error)) => {
            tracing::warn!(%error, "redis unreachable, idempotency keys use postgres only");
        }
        Err(_) => tracing::warn!("redis unreachable, idempotency keys use postgres only"),
    }
    let keys = KeyStore::with_cache(pool.clone(), redis_manager);

    let probes = Probes::new(BTreeMap::from([(
        "postgres".to_owned(),
        health::postgres_check(pool.clone()),
    )]));
    let router = metrics::instrument(http::observability(
        wallet::http::router(service.clone(), keys.clone(), verifier.clone())
            .merge(probes.clone().router())
            .merge(metrics::router())
            .merge(mtls::allow_router(
                debug::router(SERVICE, env!("CARGO_PKG_VERSION")),
                &["ops"],
            )),
    ));

    // rust-micro gRPC server for the gateway and transfer services, over mTLS.
    // Only the gateway may call WalletService, and only transfer may hold money.
    let authorizer = mtls::grpc_authorizer(&[
        ("WalletService", &["gateway"]),
        ("HoldService", &["transfer"]),
    ]);
    let rpc = micro::grpc_service(
        &micro_config,
        SERVICE,
        env!("CARGO_PKG_VERSION"),
        &config.grpc_addr,
        registry.clone(),
        micro::grpc_server_transport(Some(&credentials)),
        vec![authorizer],
    )?;
    wallet::grpc::register(
        rpc.server(),
        service.clone(),
        keys.clone(),
        verifier.clone(),
    )?;
    rpc.start()
        .await
        .map_err(|error| AppError::internal(error).context("wallet rpc start"))?;
    tracing::info!(
        addr = %rpc.server().address().unwrap_or_default(),
        "grpc server listening"
    );

    let (stop_tx, stop_rx) = watch::channel(false);

    // Forget expired idempotency keys, once an hour.
    let cleanup_task = tokio::spawn({
        let keys = keys.clone();
        let stop = stop_rx.clone();
        async move {
            keys.cleanup_loop(
                Duration::from_secs(60 * 60),
                runtime::wait_for_shutdown(stop),
            )
            .await;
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

    let relay = Relay::new(pool.clone(), jetstream.clone());
    let relay_task = tokio::spawn({
        let stop = stop_rx.clone();
        async move {
            relay.run_until(runtime::wait_for_shutdown(stop)).await;
        }
    });

    let job = wallet::reconcile_job(store.clone(), config.reconcile_every, config.reconcile_at);
    let runner = Arc::new(Runner::new(pool.clone(), vec![job]));
    let elector = Elector::new(config.database_url.clone(), "wallet-jobs");
    let leader_task = tokio::spawn({
        let stop = stop_rx.clone();
        async move {
            elector
                .run_until(
                    move |stop_rx| {
                        let runner = runner.clone();
                        Box::pin(async move {
                            runner.run_until(runtime::wait_for_shutdown(stop_rx)).await;
                        })
                    },
                    stop,
                )
                .await;
        }
    });

    let web = micro::web_service(
        "wallet-web",
        env!("CARGO_PKG_VERSION"),
        &config.http_addr,
        router,
        registry,
    )
    .with_shutdown_timeout(shutdown_timeout);
    web.start()
        .await
        .map_err(|error| AppError::internal(error).context("wallet web start"))?;
    tracing::info!(addr = %web.address().unwrap_or_default(), "listening");

    runtime::shutdown_signal().await;
    tracing::info!("shutting down gracefully");
    probes.drain(config.drain_delay).await;
    let _ = stop_tx.send(true);
    web.stop()
        .await
        .map_err(|error| AppError::internal(error).context("wallet web stop"))?;
    tracing::info!("http server stopped");

    let _ = internal_task.await;
    let _ = relay_task.await;
    let _ = leader_task.await;
    let _ = cleanup_task.await;
    rpc.stop()
        .await
        .map_err(|error| AppError::internal(error).context("wallet rpc stop"))?;
    tracing::info!("relay, jobs, grpc and internal servers stopped");

    let _ = nats_client.flush().await;
    pool.close().await;
    reports.close().await;
    tracing::info!("nats and database pools closed");

    telemetry.shutdown().await;
    Ok(())
}
