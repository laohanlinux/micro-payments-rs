//! Everything the webhook service reads from its environment.

use std::time::Duration;

use tracing::Level;

use micro_payments_rs::platform::config::{ConfigError, Env, InvalidValue, parse_duration};

pub use micro_payments_rs::platform::config::LogFormat;

use crate::domain::worker::DEFAULT_SCHEDULE;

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
    pub nats_url: String,
    pub public_key_file: String,
    /// The wait before each retry.
    pub retry_schedule: Vec<Duration>,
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
    let db_max_conns = env.int("WEBHOOK_DB_MAX_CONNS", 10);
    if !(1..=100).contains(&db_max_conns) {
        env.invalid("WEBHOOK_DB_MAX_CONNS", "must be between 1 and 100");
    }

    let config = Config {
        env: environment,
        http_addr: env.string("WEBHOOK_HTTP_ADDR", ":8085"),
        grpc_addr: env.string("WEBHOOK_GRPC_ADDR", ":9085"),
        shutdown_timeout: env.duration("WEBHOOK_SHUTDOWN_TIMEOUT", Duration::from_secs(10)),
        drain_delay: env.duration("WEBHOOK_DRAIN_DELAY", Duration::ZERO),
        log_level: env.parse("LOG_LEVEL", Level::INFO, |value| {
            value.parse::<Level>().map_err(|_| InvalidValue)
        }),
        log_format,
        database_url: env.required("WEBHOOK_DATABASE_URL"),
        db_max_conns: db_max_conns.max(0) as u32,
        nats_url: env.string("WEBHOOK_NATS_URL", "nats://localhost:4222"),
        public_key_file: env.required("WEBHOOK_AUTH_PUBLIC_KEY_FILE"),
        retry_schedule: env.parse(
            "WEBHOOK_RETRY_SCHEDULE",
            DEFAULT_SCHEDULE.to_vec(),
            |value| parse_durations(value).ok_or(InvalidValue),
        ),
        tls_dir: env.string("WEBHOOK_TLS_DIR", "secrets/tls/webhook"),
        internal_addr: env.string("WEBHOOK_INTERNAL_ADDR", ":9095"),
    };

    match env.error() {
        Some(error) => Err(error),
        None => Ok(config),
    }
}

/// Reads a list of durations, like `5s,1m,1h`.
pub fn parse_durations(value: &str) -> Option<Vec<Duration>> {
    let mut durations = Vec::new();
    for field in value.split(',') {
        durations.push(parse_duration(field.trim()).ok()?);
    }
    Some(durations)
}
