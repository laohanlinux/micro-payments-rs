//! Per-user transfer velocity counters in Redis, shared by every instance.

use std::time::Duration;

use redis::{Script, aio::ConnectionManager};
use uuid::Uuid;

use micro_payments_rs::platform::errors::AppError;

use crate::domain::risk::Recent;

/// A sliding window over one user's transfers. KEYS[1] is a sorted set: each
/// member is a transfer, "id:amount", scored by when we first saw it. ARGV is
/// the member, then the count window and the amount window, in milliseconds.
const VELOCITY_LUA: &str = r#"
local t = redis.call('TIME')
local now = tonumber(t[1]) * 1000 + math.floor(tonumber(t[2]) / 1000)
local count_window = tonumber(ARGV[2])
local amount_window = tonumber(ARGV[3])

redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', now - amount_window)
redis.call('ZADD', KEYS[1], 'NX', now, ARGV[1])
redis.call('PEXPIRE', KEYS[1], amount_window)

local count = redis.call('ZCOUNT', KEYS[1], now - count_window, '+inf')
local amount = 0
for _, member in ipairs(redis.call('ZRANGE', KEYS[1], 0, -1)) do
  amount = amount + tonumber(string.match(member, ':(%d+)$'))
end
return {count, amount}
"#;

/// Keeps each user's recent transfers in Redis, so every instance of the
/// transfer service sees the same numbers.
#[derive(Clone)]
pub struct Velocity {
    client: ConnectionManager,
    count_window: Duration,
    amount_window: Duration,
}

impl Velocity {
    pub fn new(client: ConnectionManager, count_window: Duration, amount_window: Duration) -> Self {
        Self {
            client,
            count_window,
            amount_window,
        }
    }

    /// Connects to Redis at `url` lazily: an outage at startup is not fatal,
    /// and reads are retried once Redis is back.
    pub async fn connect(
        url: &str,
        count_window: Duration,
        amount_window: Duration,
    ) -> Result<Self, AppError> {
        let manager = micro_payments_rs::platform::redis::connection_manager(url)?;
        Ok(Self::new(manager, count_window, amount_window))
    }

    /// Adds transfer `id`, of `amount`, to `user`'s recent transfers, once,
    /// and returns them, this one included.
    pub async fn record(&self, user: Uuid, id: Uuid, amount: i64) -> Result<Recent, AppError> {
        let key = format!("risk:velocity:{user}");
        let member = format!("{id}:{amount}");
        let mut client = self.client.clone();
        let values: Vec<i64> = Script::new(VELOCITY_LUA)
            .key(key)
            .arg(member)
            .arg(self.count_window.as_millis() as i64)
            .arg(self.amount_window.as_millis() as i64)
            .invoke_async(&mut client)
            .await
            .map_err(|error| AppError::internal(error).context(format!("velocity of {user}")))?;
        let count = values.first().copied().unwrap_or(0);
        let amount = values.get(1).copied().unwrap_or(0);
        Ok(Recent { count, amount })
    }
}
