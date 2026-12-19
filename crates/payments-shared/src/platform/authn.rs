//! Access-token verification: EdDSA JWTs issued by the auth service.

use std::{fs, path::Path};

use base64::Engine as _;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::platform::errors::AppError;

pub const ISSUER: &str = "payments-auth";
pub const AUDIENCE: &str = "payments-api";

const LEEWAY_SECONDS: u64 = 30;
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("authn: {0}")]
    Key(String),
}

/// The roles a payments user may hold in addition to moving their own money.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Reviewer,
}

impl Role {
    /// Canonical order for storing and presenting a user's roles.
    pub const ALL: [Self; 2] = [Self::Admin, Self::Reviewer];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Reviewer => "reviewer",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "admin" => Some(Self::Admin),
            "reviewer" => Some(Self::Reviewer),
            _ => None,
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub roles: Vec<String>,
}

impl User {
    pub fn has_role(&self, role: Role) -> bool {
        self.roles.iter().any(|held| held == role.as_str())
    }
}

#[derive(Debug, Deserialize)]
struct Claims {
    sub: String,
    #[serde(default)]
    roles: Vec<String>,
}

#[derive(Clone)]
pub struct Verifier {
    decoding: DecodingKey,
    key_id: String,
    validation: Validation,
}

impl Verifier {
    /// Builds a verifier from an Ed25519 public key: 32 raw bytes.
    pub fn from_public_key(public_key: &[u8]) -> Result<Self, AuthError> {
        if public_key.len() != 32 {
            return Err(AuthError::Key(format!(
                "an Ed25519 public key is 32 bytes, not {}",
                public_key.len()
            )));
        }
        let mut validation = Validation::new(Algorithm::EdDSA);
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[AUDIENCE]);
        validation.set_required_spec_claims(&["exp"]);
        validation.leeway = LEEWAY_SECONDS;

        Ok(Self {
            decoding: DecodingKey::from_ed_der(public_key),
            key_id: key_id(public_key),
            validation,
        })
    }

    /// Builds a verifier from a PEM public key in PKIX form.
    pub fn from_pem(pem: &[u8]) -> Result<Self, AuthError> {
        Self::from_public_key(&read_public_key(pem)?)
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub fn verify(&self, token: &str) -> Result<User, AppError> {
        let header = decode_header(token).map_err(|_| invalid_token())?;
        if header.alg != Algorithm::EdDSA || header.kid.as_deref() != Some(self.key_id.as_str()) {
            return Err(invalid_token());
        }

        let data = decode::<Claims>(token, &self.decoding, &self.validation)
            .map_err(|_| invalid_token())?;
        let id = Uuid::parse_str(&data.claims.sub).map_err(|_| invalid_token())?;
        Ok(User {
            id,
            roles: data.claims.roles,
        })
    }
}

/// Names a public key the way tokens carry it: the start of its SHA-256.
pub fn key_id(public_key: &[u8]) -> String {
    let digest = Sha256::digest(public_key);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&digest[..8])
}

/// Reads a PKIX PEM public key, and returns its raw 32 Ed25519 bytes.
pub fn read_public_key(pem: &[u8]) -> Result<[u8; 32], AuthError> {
    let text = std::str::from_utf8(pem)
        .map_err(|_| AuthError::Key("a public key must be UTF-8 PEM".to_owned()))?;
    let body = text
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect::<String>();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .map_err(|_| AuthError::Key("a public key must be base64 PEM".to_owned()))?;
    if der.len() != 44 || der[..12] != ED25519_SPKI_PREFIX {
        return Err(AuthError::Key("not an Ed25519 PKIX public key".to_owned()));
    }
    let mut key = [0_u8; 32];
    key.copy_from_slice(&der[12..]);
    Ok(key)
}

pub fn read_public_key_file(path: impl AsRef<Path>) -> Result<[u8; 32], AuthError> {
    let path = path.as_ref();
    let pem =
        fs::read(path).map_err(|error| AuthError::Key(format!("{}: {error}", path.display())))?;
    read_public_key(&pem)
}

/// The token in an `Authorization: Bearer <token>` value, or `""`.
pub fn bearer(value: &str) -> &str {
    match value.split_once(' ') {
        Some((scheme, token)) if scheme.eq_ignore_ascii_case("Bearer") => token,
        _ => "",
    }
}

pub fn missing_token() -> AppError {
    AppError::unauthenticated().detail("missing bearer token")
}

pub fn invalid_token() -> AppError {
    AppError::unauthenticated().detail("invalid or expired access token")
}
