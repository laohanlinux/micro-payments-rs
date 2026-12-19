//! Everything the gateway reads from its environment.

use std::time::Duration;

use reqwest::Url;
use tracing::Level;

pub use crate::platform::config::LogFormat;
use crate::platform::config::{ConfigError, Env, InvalidValue};

#[derive(Clone, Debug)]
pub struct Config {
    pub env: String,
    pub http_addr: String,
    pub metrics_addr: String,
    pub shutdown_timeout: Duration,
    pub drain_delay: Duration,
    pub log_level: Level,
    pub log_format: LogFormat,
    pub wallet_addr: String,
    pub redis_url: String,
    pub public_key_file: String,
    pub ip_limit: i64,
    pub user_limit: i64,
    pub origins: Vec<String>,
    pub trust_proxy: bool,
    pub auth_url: Url,
    pub transfer_url: Url,
    pub webhook_url: Url,
    pub wallet_url: Url,
    pub tls_dir: String,
    pub internal_addr: String,
}

fn parse_url(value: &str) -> Result<Url, InvalidValue> {
    value.parse().map_err(|_| InvalidValue)
}

fn default_url(value: &str) -> Url {
    Url::parse(value).expect("the default URL is valid")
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
    let ip_limit = env.int("GATEWAY_IP_LIMIT", 20);
    let user_limit = env.int("GATEWAY_USER_LIMIT", 120);
    if ip_limit < 1 || user_limit < 1 {
        env.invalid(
            "GATEWAY_IP_LIMIT, GATEWAY_USER_LIMIT",
            "must be at least 1 a minute",
        );
    }

    let origins = env
        .string("GATEWAY_CORS_ORIGINS", "http://localhost:5173")
        .split(',')
        .map(str::to_owned)
        .collect();

    let config = Config {
        env: environment,
        http_addr: env.string("GATEWAY_HTTP_ADDR", ":8080"),
        metrics_addr: env.string("GATEWAY_METRICS_ADDR", ":9080"),
        shutdown_timeout: env.duration("GATEWAY_SHUTDOWN_TIMEOUT", Duration::from_secs(10)),
        drain_delay: env.duration("GATEWAY_DRAIN_DELAY", Duration::ZERO),
        log_level: env.parse("LOG_LEVEL", Level::INFO, |value| {
            value.parse::<Level>().map_err(|_| InvalidValue)
        }),
        log_format,
        wallet_addr: env.string("GATEWAY_WALLET_ADDR", "dns:///localhost:9081"),
        redis_url: env.string("GATEWAY_REDIS_URL", "redis://localhost:6379/0"),
        public_key_file: env.required("GATEWAY_AUTH_PUBLIC_KEY_FILE"),
        ip_limit,
        user_limit,
        origins,
        trust_proxy: env.bool("GATEWAY_TRUST_PROXY", false),
        auth_url: env.parse(
            "GATEWAY_AUTH_URL",
            default_url("http://localhost:8082"),
            parse_url,
        ),
        transfer_url: env.parse(
            "GATEWAY_TRANSFER_URL",
            default_url("http://localhost:8083"),
            parse_url,
        ),
        webhook_url: env.parse(
            "GATEWAY_WEBHOOK_URL",
            default_url("http://localhost:8085"),
            parse_url,
        ),
        wallet_url: env.parse(
            "GATEWAY_WALLET_URL",
            default_url("http://localhost:8081"),
            parse_url,
        ),
        tls_dir: env.string("GATEWAY_TLS_DIR", "secrets/tls/gateway"),
        internal_addr: env.string("GATEWAY_INTERNAL_ADDR", ":9088"),
    };

    match env.error() {
        Some(error) => Err(error),
        None => Ok(config),
    }
}
