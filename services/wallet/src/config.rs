//! Everything the wallet service reads from its environment.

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
    pub db_report_conns: u32,
    pub redis_url: String,
    pub public_key_file: String,
    pub nats_url: String,
    pub nats_replicas: i64,
    pub fx_quote_ttl: Duration,
    pub fx_fee_bps: i64,
    pub reconcile_every: Duration,
    pub reconcile_at: Duration,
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
    let db_max_conns = env.int("WALLET_DB_MAX_CONNS", 10);
    let db_report_conns = env.int("WALLET_DB_REPORT_CONNS", 2);
    let nats_replicas = env.int("WALLET_NATS_REPLICAS", 1);
    let fx_fee_bps = env.int("WALLET_FX_FEE_BPS", 50);
    let reconcile_every = env.duration("WALLET_RECONCILE_EVERY", Duration::from_secs(24 * 60 * 60));

    if !(1..=100).contains(&db_max_conns) {
        env.invalid("WALLET_DB_MAX_CONNS", "must be between 1 and 100");
    }
    if !(1..=db_max_conns).contains(&db_report_conns) {
        env.invalid(
            "WALLET_DB_REPORT_CONNS",
            "must be between 1 and WALLET_DB_MAX_CONNS",
        );
    }
    if !(1..=5).contains(&nats_replicas) {
        env.invalid("WALLET_NATS_REPLICAS", "must be between 1 and 5");
    }
    if !(0..=1000).contains(&fx_fee_bps) {
        env.invalid(
            "WALLET_FX_FEE_BPS",
            "must be between 0 and 1000: ten percent",
        );
    }
    if reconcile_every < Duration::from_secs(1) {
        env.invalid("WALLET_RECONCILE_EVERY", "must be at least 1s");
    }

    let config = Config {
        env: environment,
        http_addr: env.string("WALLET_HTTP_ADDR", ":8081"),
        grpc_addr: env.string("WALLET_GRPC_ADDR", ":9081"),
        shutdown_timeout: env.duration("WALLET_SHUTDOWN_TIMEOUT", Duration::from_secs(10)),
        drain_delay: env.duration("WALLET_DRAIN_DELAY", Duration::ZERO),
        log_level: env.parse("LOG_LEVEL", Level::INFO, |value| {
            value.parse::<Level>().map_err(|_| InvalidValue)
        }),
        log_format,
        database_url: env.required("WALLET_DATABASE_URL"),
        db_max_conns: db_max_conns.max(0) as u32,
        db_report_conns: db_report_conns.max(0) as u32,
        redis_url: env.string("WALLET_REDIS_URL", "redis://localhost:6379/0"),
        public_key_file: env.required("WALLET_AUTH_PUBLIC_KEY_FILE"),
        nats_url: env.string("WALLET_NATS_URL", "nats://localhost:4222"),
        nats_replicas,
        fx_quote_ttl: env.duration("WALLET_FX_QUOTE_TTL", Duration::from_secs(30)),
        fx_fee_bps,
        reconcile_every,
        reconcile_at: env.duration("WALLET_RECONCILE_AT", Duration::from_secs(2 * 60 * 60)),
        tls_dir: env.string("WALLET_TLS_DIR", "secrets/tls/wallet"),
        internal_addr: env.string("WALLET_INTERNAL_ADDR", ":9091"),
    };

    match env.error() {
        Some(error) => Err(error),
        None => Ok(config),
    }
}
