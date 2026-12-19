//! Shared runtime primitives for every payments service.

pub mod audit;
pub mod authn;
pub mod config;
pub mod debug;
pub mod errors;
pub mod health;
pub mod http;
pub mod idempotency;
pub mod jobs;
pub mod metrics;
pub mod micro;
pub mod mtls;
pub mod nats;
pub mod outbox;
pub mod postgres;
pub mod profiling;
pub mod redis;
pub mod request_context;
pub mod runtime;
pub mod telemetry;

pub use config::{ConfigError, Env, InvalidValue, parse_bool, parse_duration};
pub use errors::{AppError, ErrorKind, Validation};
pub use postgres::{MAX_ATTEMPTS, Retryable, connect, retry};
