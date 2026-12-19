//! A short-lived cache in front of the auth service.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use uuid::Uuid;

use micro_payments_rs::platform::errors::AppError;

use crate::domain::users::Users;

/// Once the cache is full, it starts over.
const MAX_CACHED: usize = 10_000;

struct CachedEmail {
    email: String,
    expires: Instant,
}

/// Remembers addresses for a while. A transfer sends two emails, and an
/// active user gets many, so most lookups never reach auth. A changed address
/// is picked up within `ttl`.
pub struct CachedUsers {
    users: Arc<dyn Users>,
    ttl: Duration,
    entries: Mutex<HashMap<Uuid, CachedEmail>>,
}

impl CachedUsers {
    pub fn new(users: Arc<dyn Users>, ttl: Duration) -> Self {
        Self {
            users,
            ttl,
            entries: Mutex::new(HashMap::new()),
        }
    }
}

#[rust_micro::async_trait]
impl Users for CachedUsers {
    async fn email(&self, id: Uuid) -> Result<String, AppError> {
        {
            let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = entries.get(&id)
                && Instant::now() < entry.expires
            {
                return Ok(entry.email.clone());
            }
        }
        // Not while holding the lock: one slow call to auth would stall them all.
        let email = self.users.email(id).await?;
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if entries.len() >= MAX_CACHED {
            entries.clear();
        }
        entries.insert(
            id,
            CachedEmail {
                email: email.clone(),
                expires: Instant::now() + self.ttl,
            },
        );
        Ok(email)
    }
}
