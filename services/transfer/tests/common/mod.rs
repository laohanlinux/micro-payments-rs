//! Test-only access-token minting for shared integration tests.

#![allow(dead_code)]

use std::time::Duration;

use chrono::{DateTime, Utc};
use ed25519_dalek::SigningKey;
use ed25519_dalek::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use micro_payments_rs::platform::authn::{self, AUDIENCE, ISSUER};
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("auth: {0}")]
    Key(String),
    #[error("auth: {0}")]
    Encode(#[from] jsonwebtoken::errors::Error),
}

#[derive(Clone)]
pub struct Signer {
    encoding: EncodingKey,
    public_key: [u8; 32],
    key_id: String,
    ttl: Duration,
}

impl Signer {
    pub fn from_pem(pem: &[u8], ttl: Duration) -> Result<Self, TokenError> {
        let pem = std::str::from_utf8(pem)
            .map_err(|_| TokenError::Key("a signing key must be UTF-8 PEM".to_owned()))?;
        let signing =
            SigningKey::from_pkcs8_pem(pem).map_err(|error| TokenError::Key(error.to_string()))?;
        let public_key = signing.verifying_key().to_bytes();
        let der = signing
            .to_pkcs8_der()
            .map_err(|error| TokenError::Key(error.to_string()))?;
        Ok(Self {
            encoding: EncodingKey::from_ed_der(der.as_bytes()),
            key_id: authn::key_id(&public_key),
            public_key,
            ttl,
        })
    }

    pub fn public_key(&self) -> &[u8; 32] {
        &self.public_key
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    pub fn issue(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
        roles: &[String],
    ) -> Result<String, TokenError> {
        let expires_at = now + chrono::Duration::seconds(self.ttl.as_secs() as i64);
        let claims = Claims {
            iss: ISSUER,
            sub: user_id.to_string(),
            aud: vec![AUDIENCE],
            iat: now.timestamp(),
            exp: expires_at.timestamp(),
            jti: Uuid::new_v4().to_string(),
            roles: (!roles.is_empty()).then(|| roles.to_vec()),
        };
        let mut header = Header::new(Algorithm::EdDSA);
        header.kid = Some(self.key_id.clone());
        Ok(encode(&header, &claims, &self.encoding)?)
    }
}

#[derive(Serialize)]
struct Claims {
    iss: &'static str,
    sub: String,
    aud: Vec<&'static str>,
    iat: i64,
    exp: i64,
    jti: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    roles: Option<Vec<String>>,
}
