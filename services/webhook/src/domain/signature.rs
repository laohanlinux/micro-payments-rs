//! Standard Webhooks' signing scheme: an HMAC-SHA256 of the message's ID,
//! timestamp and body, sent in three headers.

use std::time::Duration;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit as _, Mac as _};
use http::{HeaderMap, HeaderName, HeaderValue};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;

/// The headers every delivery carries.
pub const HEADER_ID: &str = "Webhook-Id";
pub const HEADER_TIMESTAMP: &str = "Webhook-Timestamp";
pub const HEADER_SIGNATURE: &str = "Webhook-Signature";

/// How far a message's timestamp may be from the receiver's clock.
pub const TOLERANCE: Duration = Duration::from_secs(5 * 60);

const SECRET_PREFIX: &str = "whsec_";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    #[error("signature: missing webhook headers")]
    MissingHeaders,
    #[error("signature: timestamp outside the tolerance")]
    Timestamp,
    #[error("signature: no signature matches")]
    NoMatch,
    #[error("signature: invalid secret: {0}")]
    InvalidSecret(String),
}

/// A new random secret: `whsec_`, then 32 bytes in base64.
pub fn new_secret() -> String {
    let mut key = [0_u8; 32];
    getrandom::fill(&mut key).expect("the operating system random source is unavailable");
    format!(
        "{SECRET_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(key)
    )
}

/// `v1`, then the base64 HMAC-SHA256 of `id.timestamp.body`.
fn mac(secret: &str, id: &str, timestamp: i64, body: &[u8]) -> Result<String, SignatureError> {
    let key = secret.strip_prefix(SECRET_PREFIX).unwrap_or(secret);
    let key = base64::engine::general_purpose::STANDARD
        .decode(key)
        .map_err(|error| SignatureError::InvalidSecret(error.to_string()))?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key)
        .map_err(|error| SignatureError::InvalidSecret(error.to_string()))?;
    mac.update(format!("{id}.{timestamp}.").as_bytes());
    mac.update(body);
    let digest = mac.finalize().into_bytes();
    Ok(format!(
        "v1,{}",
        base64::engine::general_purpose::STANDARD.encode(digest)
    ))
}

/// Sets the three headers on `headers`, for a message with this id and body,
/// sent at `at`.
pub fn sign(
    headers: &mut HeaderMap,
    secret: &str,
    id: &str,
    at: DateTime<Utc>,
    body: &[u8],
) -> Result<(), SignatureError> {
    let timestamp = at.timestamp();
    let signature = mac(secret, id, timestamp, body)?;
    let id_value = HeaderValue::from_str(id)
        .map_err(|error| SignatureError::InvalidSecret(error.to_string()))?;
    let timestamp_value = HeaderValue::from_str(&timestamp.to_string())
        .map_err(|error| SignatureError::InvalidSecret(error.to_string()))?;
    let signature_value = HeaderValue::from_str(&signature)
        .map_err(|error| SignatureError::InvalidSecret(error.to_string()))?;
    headers.insert(HeaderName::from_static("webhook-id"), id_value);
    headers.insert(
        HeaderName::from_static("webhook-timestamp"),
        timestamp_value,
    );
    headers.insert(
        HeaderName::from_static("webhook-signature"),
        signature_value,
    );
    Ok(())
}

/// Checks that a message was signed with `secret`, and recently: `now` is the
/// receiver's clock. Run it on the raw body, before decoding anything.
pub fn verify(
    headers: &HeaderMap,
    secret: &str,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<(), SignatureError> {
    let id = headers
        .get(HEADER_ID)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let timestamp = headers
        .get(HEADER_TIMESTAMP)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let signatures = headers
        .get(HEADER_SIGNATURE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if id.is_empty() || timestamp.is_empty() || signatures.is_empty() {
        return Err(SignatureError::MissingHeaders);
    }
    let seconds = timestamp
        .parse::<i64>()
        .map_err(|_| SignatureError::Timestamp)?;
    let tolerance = TOLERANCE.as_secs() as i64;
    let difference = now.timestamp().saturating_sub(seconds);
    if difference > tolerance || difference < -tolerance {
        return Err(SignatureError::Timestamp);
    }
    let expected = mac(secret, id, seconds, body)?;
    for candidate in signatures.split_whitespace() {
        if candidate.as_bytes().ct_eq(expected.as_bytes()).into() {
            return Ok(());
        }
    }
    Err(SignatureError::NoMatch)
}
