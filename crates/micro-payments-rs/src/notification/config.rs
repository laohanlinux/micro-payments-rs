//! Everything the notification service reads from its environment.

use std::time::Duration;

use tracing::Level;

use crate::platform::config::{ConfigError, Env, InvalidValue, LogFormat};

#[derive(Clone, Debug)]
pub struct Config {
    pub env: String,
    pub http_addr: String,
    pub shutdown_timeout: Duration,
    pub drain_delay: Duration,
    pub log_level: Level,
    pub log_format: LogFormat,
    pub database_url: String,
    pub db_max_conns: u32,
    pub nats_url: String,
    pub auth_url: String,
    pub smtp_addr: String,
    pub tls_dir: String,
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
    let db_max_conns = env.int("NOTIFICATION_DB_MAX_CONNS", 10);
    if !(1..=100).contains(&db_max_conns) {
        env.invalid("NOTIFICATION_DB_MAX_CONNS", "must be between 1 and 100");
    }

    let config = Config {
        env: environment,
        http_addr: env.string("NOTIFICATION_HTTP_ADDR", ":8084"),
        shutdown_timeout: env.duration("NOTIFICATION_SHUTDOWN_TIMEOUT", Duration::from_secs(10)),
        drain_delay: env.duration("NOTIFICATION_DRAIN_DELAY", Duration::ZERO),
        log_level: env.parse("LOG_LEVEL", Level::INFO, |value| {
            value.parse::<Level>().map_err(|_| InvalidValue)
        }),
        log_format,
        database_url: env.required("NOTIFICATION_DATABASE_URL"),
        db_max_conns: db_max_conns.max(0) as u32,
        nats_url: env.string("NOTIFICATION_NATS_URL", "nats://localhost:4222"),
        auth_url: env.string("NOTIFICATION_AUTH_URL", "https://localhost:9082"),
        smtp_addr: env.string("NOTIFICATION_SMTP_ADDR", "localhost:1025"),
        tls_dir: env.string("NOTIFICATION_TLS_DIR", "secrets/tls/notification"),
    };

    match env.error() {
        Some(error) => Err(error),
        None => Ok(config),
    }
}
