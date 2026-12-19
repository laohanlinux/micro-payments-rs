//! Per-client token buckets in Redis, shared by every gateway instance.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::HeaderValue,
    middleware::Next,
    response::Response,
};
use redis::{Script, aio::ConnectionManager};

use crate::errors::rate_limited;
use micro_payments_rs::platform::{authn::User, errors::AppError, http::error_response};

/// A token bucket. KEYS[1] holds up to ARGV[1] tokens, refilled evenly over
/// ARGV[2] milliseconds, and every request takes one.
const TOKEN_BUCKET_LUA: &str = r#"
local limit = tonumber(ARGV[1])
local period = tonumber(ARGV[2])

local t = redis.call('TIME')
local now = tonumber(t[1]) * 1000 + math.floor(tonumber(t[2]) / 1000)

local bucket = redis.call('HMGET', KEYS[1], 'tokens', 'at')
local tokens = tonumber(bucket[1]) or limit
local at = tonumber(bucket[2]) or now
tokens = math.min(limit, tokens + (now - at) * limit / period)

local allowed = 0
if tokens >= 1 then
  tokens = tokens - 1
  allowed = 1
end
redis.call('HSET', KEYS[1], 'tokens', tokens, 'at', now)
redis.call('PEXPIRE', KEYS[1], period)

local wait = math.ceil(math.max(0, 1 - tokens) * period / limit)
return {allowed, math.floor(tokens), wait}
"#;

/// The limiter's answer for one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub allowed: bool,
    /// Requests left right now.
    pub remaining: i64,
    /// Until the next request is allowed.
    pub retry_after: Duration,
}

/// Allows each client `limit` requests per `period`.
pub struct Limiter {
    client: Option<ConnectionManager>,
    limit: i64,
    period: Duration,
}

impl Limiter {
    pub fn new(client: ConnectionManager, limit: i64, period: Duration) -> Self {
        Self {
            client: Some(client),
            limit,
            period,
        }
    }

    /// A limiter with no Redis: every request is allowed.
    pub fn disabled(limit: i64, period: Duration) -> Self {
        Self {
            client: None,
            limit,
            period,
        }
    }

    pub fn limit(&self) -> i64 {
        self.limit
    }

    /// Takes a token from `key`'s bucket, if there's one left.
    pub async fn allow(&self, key: &str) -> Result<Decision, AppError> {
        let Some(client) = &self.client else {
            return Ok(Decision {
                allowed: true,
                remaining: self.limit,
                retry_after: Duration::ZERO,
            });
        };
        let mut client = client.clone();
        let result: Vec<i64> = Script::new(TOKEN_BUCKET_LUA)
            .key(format!("ratelimit:{key}"))
            .arg(self.limit)
            .arg(self.period.as_millis() as i64)
            .invoke_async(&mut client)
            .await
            .map_err(|error| AppError::internal(error).context(format!("rate limit {key}")))?;
        let allowed = result.first().copied().unwrap_or(0) == 1;
        let remaining = result.get(1).copied().unwrap_or(0);
        let wait_ms = result.get(2).copied().unwrap_or(0).max(0) as u64;
        Ok(Decision {
            allowed,
            remaining,
            retry_after: Duration::from_millis(wait_ms),
        })
    }
}

#[derive(Clone)]
pub struct RateLimitState {
    pub limiter: Arc<Limiter>,
    pub key: Arc<dyn Fn(&Request) -> String + Send + Sync>,
}

/// Limits requests per client, as `state.key` names them. If Redis is down,
/// requests are allowed: the limiter must not take the whole API down.
pub async fn middleware(
    State(state): State<RateLimitState>,
    request: Request,
    next: Next,
) -> Response {
    let key = (state.key)(&request);
    let decision = match state.limiter.allow(&key).await {
        Ok(decision) => decision,
        Err(error) => {
            tracing::warn!(%error, "rate limiter unavailable, request allowed");
            return next.run(request).await;
        }
    };
    let limit = state.limiter.limit();
    if !decision.allowed {
        let mut response = error_response(&rate_limited(), None);
        let headers = response.headers_mut();
        set_limit_headers(headers, limit, decision.remaining);
        let seconds = decision.retry_after.as_secs_f64().ceil() as i64;
        if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
            headers.insert("Retry-After", value);
        }
        return response;
    }
    let mut response = next.run(request).await;
    set_limit_headers(response.headers_mut(), limit, decision.remaining);
    response
}

fn set_limit_headers(headers: &mut axum::http::HeaderMap, limit: i64, remaining: i64) {
    if let Ok(value) = HeaderValue::from_str(&limit.to_string()) {
        headers.insert("X-RateLimit-Limit", value);
    }
    if let Ok(value) = HeaderValue::from_str(&remaining.to_string()) {
        headers.insert("X-RateLimit-Remaining", value);
    }
}

/// Keys public routes on the client's IP address. Behind a trusted proxy,
/// the original address is the first `X-Forwarded-For` entry.
pub fn client_ip_key(trust_proxy: bool) -> Arc<dyn Fn(&Request) -> String + Send + Sync> {
    Arc::new(move |request: &Request| {
        let mut ip = remote_ip(request);
        if trust_proxy
            && let Some(forwarded) = request
                .headers()
                .get("x-forwarded-for")
                .and_then(|value| value.to_str().ok())
            && let Some(first) = forwarded.split(',').next()
            && !first.trim().is_empty()
        {
            ip = first.trim().to_owned();
        }
        format!("ip:{ip}")
    })
}

/// The address the request came from, without its port.
pub fn remote_ip(request: &Request) -> String {
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip().to_string())
        .unwrap_or_default()
}

/// Keys private routes on the user that auth verification found.
pub fn user_id_key() -> Arc<dyn Fn(&Request) -> String + Send + Sync> {
    Arc::new(|request: &Request| {
        request
            .extensions()
            .get::<User>()
            .map(|user| format!("user:{}", user.id))
            .unwrap_or_else(|| "user:anonymous".to_owned())
    })
}
