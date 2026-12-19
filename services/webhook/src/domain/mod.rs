//! Webhook's domain: deliveries, fan-out, the worker, signatures, and API
//! operations.

pub mod client;
pub mod fanout;
pub mod service;
pub mod signature;
pub mod worker;

pub use client::{check_addr, check_url, new_client};
pub use fanout::{FanOut, Payload};
pub use service::{EVENT_TYPES, Service, delivery_not_found, endpoint_not_found};
pub use signature::{SignatureError, new_secret, sign, verify};
pub use worker::{BATCH_SIZE, DEFAULT_SCHEDULE, Worker};
