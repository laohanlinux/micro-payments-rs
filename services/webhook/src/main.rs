//! The webhook service binary: fans transfer events out into deliveries and
//! sends them, with retries and signatures.

use std::{collections::BTreeMap, error::Error, sync::Arc};

use micro_payments_rs::{
    db::{migrations, webhook::Queries},
    platform::{
        authn::{self, Verifier},
        config::Env,
        errors::AppError,
        health::{self, Check, Probes},
        http, metrics, micro, nats, postgres, runtime,
        telemetry::{self, Options},
    },
    webhook::{self, API, FanOut, Worker, new_client},
};
use tokio::sync::watch;

const SERVICE: &str = "webhook";

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("webhook: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut env = Env::from_env();
    let config = match webhook::config::load(&mut env) {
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
        service: SERVICE.to_owned(),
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
    let micro_config = micro::config()?;
    let registry = micro::registry(&micro_config)?;

    let production = config.env == "production";
    let queries = Queries::new(pool.clone());
    let mut worker = Worker::new(queries.clone(), new_client(production));
    worker.schedule = config.retry_schedule.clone();
    let worker = Arc::new(worker);
    let wake = worker.wake_callback();

    let nats_client = nats::connect(&config.nats_url, SERVICE).await?;
    let jetstream = async_nats::jetstream::new(nats_client.clone());

    let fanout = FanOut::new(queries.clone(), wake.clone());
    let consumer = fanout.consume(&jetstream).await?;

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
        API::new(queries.clone(), production, wake, verifier)
            .router()
            .merge(probes.clone().router())
            .merge(metrics::router()),
    ));

    let (stop_tx, stop_rx) = watch::channel(false);
    let worker_task = tokio::spawn({
        let worker = worker.clone();
        let stop = stop_rx.clone();
        async move {
            worker.run_until(runtime::wait_for_shutdown(stop)).await;
        }
    });

    let web = micro::web_service(
        "webhook-web",
        env!("CARGO_PKG_VERSION"),
        &config.http_addr,
        router,
        registry,
    )
    .with_shutdown_timeout(config.shutdown_timeout);
    web.start()
        .await
        .map_err(|error| AppError::internal(error).context("webhook web start"))?;
    tracing::info!(addr = %web.address().unwrap_or_default(), "listening");

    runtime::shutdown_signal().await;
    tracing::info!("shutting down gracefully");
    probes.drain(config.drain_delay).await;
    let _ = stop_tx.send(true);
    web.stop()
        .await
        .map_err(|error| AppError::internal(error).context("webhook web stop"))?;
    tracing::info!("server stopped");

    consumer.drain().await;
    let _ = worker_task.await;
    tracing::info!("consumer and worker stopped");

    let _ = nats_client.flush().await;
    pool.close().await;
    tracing::info!("nats and database pool closed");

    telemetry.shutdown().await;
    Ok(())
}
