//! Notification's domain: messages, user lookup, SMTP delivery, and event
//! consumption.

pub mod cache;
pub mod consume;
pub mod message;
pub mod notifier;
pub mod sender;
pub mod store;
pub mod users;

pub use cache::CachedUsers;
pub use consume::{ConsumeHandle, connect_nats};
pub use message::{Message, compose, is_permanent, money, permanent, transient};
pub use notifier::Notifier;
pub use sender::{Sender, Smtp};
pub use store::Store;
pub use users::{AuthRpcUsers, Users};
