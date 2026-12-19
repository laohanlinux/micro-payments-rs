//! Everything the transfer service reads from its environment.

use std::time::Duration;

use tracing::Level;

use micro_payments_rs::platform::config::{ConfigError, Env, InvalidValue};

pub use micro_payments_rs::platform::config::LogFormat;

use crate::domain::risk::Limits;

#[derive(Clone, Debug)]
pub struct Config {
    pub env: String,
    pub http_addr: String,
    pub grpc_addr: String,
    pub shutdown_timeout: Duration,
    pub drain_delay: Duration,
    pub log_level: Level,
    pub log_format: LogFormat,
    pub database_url: String,
    pub db_max_conns: u32,
    pub wallet_addr: String,
    pub public_key_file: String,
    pub nats_url: String,
    pub nats_replicas: i64,
    pub redis_url: String,
    pub review_timeout: Duration,
    pub risk: Limits,
    pub tls_dir: String,
    pub internal_addr: String,
}

pub fn load<F: Fn(&str) -> Option<String>>(env: &mut Env<F>) -> Result<Config, ConfigError> {
    let environment = env.one_of("APP_ENV", "development", &["development", "production"]);
    let default_format = if environment == "production" {
        "json"
    } else {
        "text"
    };
    let log_format = match env
        .one_of("LOG_FORMAT", default_format, &["text", "json"])
        .as_str()
    {
        "json" => LogFormat::Json,
        _ => LogFormat::Text,
    };
    let db_max_conns = env.int("TRANSFER_DB_MAX_CONNS", 10);
    let nats_replicas = env.int("TRANSFER_NATS_REPLICAS", 1);
    let risk = Limits {
        max_count: env.int("TRANSFER_RISK_MAX_COUNT", 5),
        count_window: env.duration("TRANSFER_RISK_COUNT_WINDOW", Duration::from_secs(10 * 60)),
        max_amount: env.int("TRANSFER_RISK_MAX_AMOUNT", 200_000),
        amount_window: env.duration(
            "TRANSFER_RISK_AMOUNT_WINDOW",
            Duration::from_secs(24 * 60 * 60),
        ),
        review_above: env.int("TRANSFER_RISK_REVIEW_ABOVE", 100_000),
        first_time_above: env.int("TRANSFER_RISK_FIRST_TIME_ABOVE", 25_000),
        new_wallet_age: env.duration(
            "TRANSFER_RISK_NEW_WALLET_AGE",
            Duration::from_secs(24 * 60 * 60),
        ),
    };

    if !(1..=100).contains(&db_max_conns) {
        env.invalid("TRANSFER_DB_MAX_CONNS", "must be between 1 and 100");
    }
    if !(1..=5).contains(&nats_replicas) {
        env.invalid("TRANSFER_NATS_REPLICAS", "must be between 1 and 5");
    }
    if risk.count_window > risk.amount_window {
        env.invalid(
            "TRANSFER_RISK_COUNT_WINDOW",
            "must not be longer than TRANSFER_RISK_AMOUNT_WINDOW",
        );
    }

    let config = Config {
        env: environment,
        http_addr: env.string("TRANSFER_HTTP_ADDR", ":8083"),
        grpc_addr: env.string("TRANSFER_GRPC_ADDR", ":9083"),
        shutdown_timeout: env.duration("TRANSFER_SHUTDOWN_TIMEOUT", Duration::from_secs(10)),
        drain_delay: env.duration("TRANSFER_DRAIN_DELAY", Duration::ZERO),
        log_level: env.parse("LOG_LEVEL", Level::INFO, |value| {
            value.parse::<Level>().map_err(|_| InvalidValue)
        }),
        log_format,
        database_url: env.required("TRANSFER_DATABASE_URL"),
        db_max_conns: db_max_conns.max(0) as u32,
        wallet_addr: env.string("TRANSFER_WALLET_ADDR", "dns:///localhost:9081"),
        public_key_file: env.required("TRANSFER_AUTH_PUBLIC_KEY_FILE"),
        nats_url: env.string("TRANSFER_NATS_URL", "nats://localhost:4222"),
        nats_replicas,
        redis_url: env.string("TRANSFER_REDIS_URL", "redis://localhost:6379/0"),
        review_timeout: env.duration("TRANSFER_REVIEW_TIMEOUT", Duration::from_secs(24 * 60 * 60)),
        risk,
        tls_dir: env.string("TRANSFER_TLS_DIR", "secrets/tls/transfer"),
        internal_addr: env.string("TRANSFER_INTERNAL_ADDR", ":9093"),
    };

    match env.error() {
        Some(error) => Err(error),
        None => Ok(config),
    }
}
