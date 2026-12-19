//! Everything the admin service reads from its environment.

use std::time::Duration;

use tracing::Level;

pub use payments_shared::platform::config::LogFormat;
use payments_shared::platform::config::{ConfigError, Env, InvalidValue};

#[derive(Clone, Debug)]
pub struct Config {
    pub env: String,
    pub http_addr: String,
    pub metrics_addr: String,
    pub auth_addr: String,
    pub transfer_addr: String,
    pub public_key_file: String,
    pub tls_dir: String,
    pub web_dir: String,
    pub public_origin: String,
    pub cookie_secure: bool,
    pub trust_proxy: bool,
    pub login_limit: i64,
    pub shutdown_timeout: Duration,
    pub drain_delay: Duration,
    pub log_level: Level,
    pub log_format: LogFormat,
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
    let login_limit = env.int("ADMIN_LOGIN_LIMIT", 10);
    if login_limit < 1 {
        env.invalid("ADMIN_LOGIN_LIMIT", "must be at least 1 a minute");
    }
    let raw_origin = env.string("ADMIN_PUBLIC_ORIGIN", "http://localhost:5173");
    let public_origin = match normalize_origin(&raw_origin) {
        Some(origin) => origin,
        None => {
            env.invalid(
                "ADMIN_PUBLIC_ORIGIN",
                "must be an http(s) origin with no path, query, or credentials",
            );
            raw_origin
        }
    };
    let default_secure = environment == "production";
    let config = Config {
        env: environment,
        http_addr: env.string("ADMIN_HTTP_ADDR", ":8090"),
        metrics_addr: env.string("ADMIN_METRICS_ADDR", ":9086"),
        auth_addr: env.string("ADMIN_AUTH_ADDR", "dns:///localhost:9082"),
        transfer_addr: env.string("ADMIN_TRANSFER_ADDR", "dns:///localhost:9083"),
        public_key_file: env.required("ADMIN_AUTH_PUBLIC_KEY_FILE"),
        tls_dir: env.string("ADMIN_TLS_DIR", "secrets/tls/admin"),
        web_dir: env.string("ADMIN_WEB_DIR", "web/admin/dist"),
        public_origin,
        cookie_secure: env.bool("ADMIN_COOKIE_SECURE", default_secure),
        trust_proxy: env.bool("ADMIN_TRUST_PROXY", false),
        login_limit,
        shutdown_timeout: env.duration("ADMIN_SHUTDOWN_TIMEOUT", Duration::from_secs(10)),
        drain_delay: env.duration("ADMIN_DRAIN_DELAY", Duration::ZERO),
        log_level: env.parse("LOG_LEVEL", Level::INFO, |value| {
            value.parse::<Level>().map_err(|_| InvalidValue)
        }),
        log_format,
    };

    match env.error() {
        Some(error) => Err(error),
        None => Ok(config),
    }
}

fn normalize_origin(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.origin().ascii_serialization())
}
