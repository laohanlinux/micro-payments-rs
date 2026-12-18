//! The notification service binary: consumes events from JetStream and sends
//! each email once.

use std::{collections::BTreeMap, error::Error, sync::Arc, time::Duration};

use micro_payments_rs::{
    db::migrations,
    events,
    notification::{self, AuthUsers, CachedUsers, Notifier, Sender, Smtp, Store, Users},
    platform::{
        config::Env,
        health::{self, Check, Probes},
        http, metrics, mtls, nats, postgres, runtime,
        telemetry::{self, Options},
    },
};

const SERVICE: &str = "notification";

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("notification: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut env = Env::from_env();
    let config = match notification::config::load(&mut env) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("notification: {error}");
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
        let version = migrations::run(&pool, notification::MIGRATIONS).await?;
        tracing::info!(schema_version = version, "database migrated");
        pool.close().await;
        telemetry.shutdown().await;
        return Ok(());
    }

    // Auth is called over mTLS: auth knows us by our certificate.
    let credentials = mtls::Config::load(&config.tls_dir)?;
    let (auth_url, auth_client) =
        credentials.reqwest_client_for("auth", &config.auth_url, Duration::from_secs(5))?;
    let users: Arc<dyn Users> = Arc::new(CachedUsers::new(
        Arc::new(AuthUsers::with_client(auth_url, auth_client)),
        Duration::from_secs(60),
    ));
    let sender: Arc<dyn Sender> = Arc::new(Smtp::new(
        config.smtp_addr.clone(),
        "no-reply@payments.example",
    ));
    let notifier = Notifier::new(Store::new(pool.clone()), users, sender);

    if runtime::flag_enabled("--replay-dead-letters") {
        let sent = notifier.replay().await?;
        tracing::info!(sent, "dead letters replayed");
        pool.close().await;
        telemetry.shutdown().await;
        return Ok(());
    }

    let nats_client = nats::connect(&config.nats_url, SERVICE).await?;
    let jetstream = async_nats::jetstream::new(nats_client.clone());

    let transfer_consumer = notifier
        .consume(&jetstream, events::transfer::STREAM, &["transfer.events.>"])
        .await?;
    let wallet_subject = events::wallet::subject(events::wallet::TRANSFER_COMPLETED);
    let wallet_consumer = notifier
        .consume(
            &jetstream,
            events::wallet::STREAM,
            &[wallet_subject.as_str()],
        )
        .await?;
    let consumers = [transfer_consumer, wallet_consumer];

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
        probes.clone().router().merge(metrics::router()),
    ));

    let http_addr = config.http_addr.clone();
    let drain_delay = config.drain_delay;
    let drain_probes = probes.clone();
    runtime::serve(&http_addr, router, config.shutdown_timeout, async move {
        runtime::shutdown_signal().await;
        tracing::info!("shutting down gracefully");
        drain_probes.drain(drain_delay).await;
    })
    .await?;
    tracing::info!("server stopped");

    for consumer in consumers {
        consumer.drain().await;
    }
    tracing::info!("consumers stopped");

    let _ = nats_client.flush().await;
    pool.close().await;
    tracing::info!("nats and database pool closed");
    telemetry.shutdown().await;
    Ok(())
}
