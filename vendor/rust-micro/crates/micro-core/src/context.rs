//! Per-request context.
//!
//! Rust has no implicit `context.Context`, so the context is an explicit
//! argument on handlers that need it. The `#[micro::handler]` macro also allows
//! omitting it for the common case.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::{auth::Account, metadata::Metadata};

/// Request-scoped values carried across the RPC boundary.
///
/// Clones share `response_metadata`, so a handler can set response metadata on
/// its copy while the server reads it after the handler returns, and a client
/// call wrapper can clone the context while still exposing response metadata to
/// the caller.
#[derive(Clone, Debug, Default)]
pub struct Context {
    id: String,
    metadata: Metadata,
    response_metadata: Arc<Mutex<Metadata>>,
    deadline: Option<Instant>,
    account: Option<Account>,
}

impl Context {
    /// Creates a context with the given request id.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }

    /// Request correlation id (`Micro-Id`).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Incoming/outgoing metadata.
    #[must_use]
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// Mutable metadata, e.g. to attach a trace id before a call.
    pub fn metadata_mut(&mut self) -> &mut Metadata {
        &mut self.metadata
    }

    /// Replaces the metadata map.
    #[must_use]
    pub fn with_metadata(mut self, metadata: Metadata) -> Self {
        self.metadata = metadata;
        self
    }

    /// Reads a single metadata value.
    #[must_use]
    pub fn value(&self, key: &str) -> Option<&str> {
        self.metadata.get(key)
    }

    /// Sets a metadata value.
    pub fn set_value(&mut self, key: impl AsRef<str>, value: impl Into<String>) {
        self.metadata.set(key, value);
    }

    /// Sets a deadline relative to now.
    pub fn set_deadline(&mut self, timeout: Duration) {
        self.deadline = Instant::now().checked_add(timeout);
    }

    /// Remaining time before the deadline, or `None` if unbounded.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// Whether the deadline has passed.
    #[must_use]
    pub fn is_expired(&self) -> bool {
        self.deadline.is_some_and(|at| Instant::now() >= at)
    }

    /// Authenticated account, when the `auth` wrapper populated one.
    #[must_use]
    pub fn account(&self) -> Option<&Account> {
        self.account.as_ref()
    }

    /// Attaches an authenticated account.
    #[must_use]
    pub fn with_account(mut self, account: Account) -> Self {
        self.account = Some(account);
        self
    }

    /// Response metadata: what a server handler returns to its caller, or what
    /// a client received from the callee.
    #[must_use]
    pub fn response_metadata(&self) -> Metadata {
        self.response_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Reads one response metadata value.
    #[must_use]
    pub fn response_value(&self, key: &str) -> Option<String> {
        self.response_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(key)
            .map(str::to_owned)
    }

    /// Sets one response metadata value, for example `x-request-id`.
    pub fn set_response_value(&self, key: impl AsRef<str>, value: impl Into<String>) {
        self.response_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set(key, value);
    }

    /// Replaces the response metadata map.
    pub fn set_response_metadata(&self, metadata: Metadata) {
        *self
            .response_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = metadata;
    }

    /// Clears response metadata, for example before a new client call.
    pub fn clear_response_metadata(&self) {
        *self
            .response_metadata
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Metadata::new();
    }

    pub(crate) fn response_metadata_handle(&self) -> Arc<Mutex<Metadata>> {
        Arc::clone(&self.response_metadata)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_deadline_is_ignored_instead_of_panicking() {
        let mut context = Context::new("1");
        context.set_deadline(Duration::MAX);
        assert!(context.remaining().is_none());
    }
}
