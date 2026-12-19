//! Everything the auth service reads from its environment.

use std::time::Duration;

use tracing::Level;

pub use micro_payments_rs::platform::config::LogFormat;
use micro_payments_rs::platform::config::{ConfigError, Env, InvalidValue};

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
    pub private_key_file: String,
    pub access_ttl: Duration,
    pub refresh_ttl: Duration,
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

    let db_max_conns = env.int("AUTH_DB_MAX_CONNS", 10);
    if !(1..=100).contains(&db_max_conns) {
        env.invalid("AUTH_DB_MAX_CONNS", "must be between 1 and 100");
    }

    let config = Config {
        env: environment,
        http_addr: env.string("AUTH_HTTP_ADDR", ":8082"),
        grpc_addr: env.string("AUTH_GRPC_ADDR", ":9082"),
        shutdown_timeout: env.duration("AUTH_SHUTDOWN_TIMEOUT", Duration::from_secs(10)),
        drain_delay: env.duration("AUTH_DRAIN_DELAY", Duration::ZERO),
        log_level: env.parse("LOG_LEVEL", Level::INFO, |value| {
            value.parse::<Level>().map_err(|_| InvalidValue)
        }),
        log_format,
        database_url: env.required("AUTH_DATABASE_URL"),
        db_max_conns: db_max_conns.max(0) as u32,
        private_key_file: env.required("AUTH_PRIVATE_KEY_FILE"),
        access_ttl: env.duration("AUTH_ACCESS_TOKEN_TTL", Duration::from_secs(15 * 60)),
        refresh_ttl: env.duration(
            "AUTH_REFRESH_TOKEN_TTL",
            Duration::from_secs(30 * 24 * 60 * 60),
        ),
        tls_dir: env.string("AUTH_TLS_DIR", "secrets/tls/auth"),
        internal_addr: env.string("AUTH_INTERNAL_ADDR", ":9092"),
    };

    if config.access_ttl < Duration::from_secs(60) || config.access_ttl > Duration::from_secs(3600)
    {
        env.invalid("AUTH_ACCESS_TOKEN_TTL", "must be between 1m and 1h");
    }
    if config.refresh_ttl <= config.access_ttl {
        env.invalid(
            "AUTH_REFRESH_TOKEN_TTL",
            "must be longer than AUTH_ACCESS_TOKEN_TTL",
        );
    }

    match env.error() {
        Some(error) => Err(error),
        None => Ok(config),
    }
}
