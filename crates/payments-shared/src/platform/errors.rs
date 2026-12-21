//! Errors shared by every service: what went wrong, not how to report it.

use std::{collections::BTreeMap, error::Error, fmt};

/// Built-in public business error codes.
///
/// The first three digits are the HTTP status and the last two identify the
/// business condition within that status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ErrorCode {
    BadRequest = 40000,
    IdempotencyKeyRequired = 40001,
    Unauthenticated = 40100,
    Forbidden = 40300,
    NotFound = 40400,
    Conflict = 40900,
    RequestInProgress = 40901,
    BodyTooLarge = 41300,
    InvalidInput = 42200,
    FailedPrecondition = 42201,
    IdempotencyKeyReused = 42202,
    InsufficientFunds = 42203,
    WalletFrozen = 42204,
    HoldSettled = 42205,
    CurrencyMismatch = 42206,
    WalletRequired = 42207,
    QuoteExpired = 42208,
    QuoteUsed = 42209,
    Stale = 42210,
    Rejected = 42211,
    Permanent = 42212,
    Undecodable = 42213,
    Webhook = 42214,
    RateLimited = 42900,
    Internal = 50000,
    UpstreamUnavailable = 50200,
    Transient = 50300,
    Unavailable = 50301,
    UpstreamTimeout = 50400,
}

impl ErrorCode {
    pub const fn code(self) -> i32 {
        self as i32
    }

    pub const fn status(self) -> u16 {
        (self as u16) / 100
    }

    pub const fn message(self) -> &'static str {
        match self {
            Self::BadRequest => "bad request",
            Self::IdempotencyKeyRequired => {
                "requests that move money need an Idempotency-Key header, of 1 to 255 characters"
            }
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not found",
            Self::Conflict => "conflict",
            Self::RequestInProgress => {
                "a request with this Idempotency-Key is still in progress, retry later"
            }
            Self::BodyTooLarge => "request body too large",
            Self::InvalidInput => "invalid input",
            Self::FailedPrecondition => "failed precondition",
            Self::IdempotencyKeyReused => {
                "this Idempotency-Key was already used for a different request"
            }
            Self::InsufficientFunds => "insufficient funds",
            Self::WalletFrozen => "wallet is frozen",
            Self::HoldSettled => "hold was already captured or released",
            Self::CurrencyMismatch => "wallets have different currencies",
            Self::WalletRequired => "open a wallet in that currency first",
            Self::QuoteExpired => "quote expired: ask for a new one",
            Self::QuoteUsed => "quote was already used",
            Self::Stale => "transfer changed since it was read",
            Self::Rejected => "rejected",
            Self::Permanent => "permanent error",
            Self::Undecodable => "undecodable message",
            Self::Webhook => "webhook delivery failed",
            Self::RateLimited => "too many requests, try again later",
            Self::Internal => "internal error",
            Self::UpstreamUnavailable => "the service is unavailable, try again later",
            Self::Transient => "temporary failure, try again later",
            Self::Unavailable => "service unavailable",
            Self::UpstreamTimeout => "the service took too long to answer",
        }
    }

    pub const fn from_code(value: i32) -> Option<Self> {
        Some(match value {
            40000 => Self::BadRequest,
            40001 => Self::IdempotencyKeyRequired,
            40100 => Self::Unauthenticated,
            40300 => Self::Forbidden,
            40400 => Self::NotFound,
            40900 => Self::Conflict,
            40901 => Self::RequestInProgress,
            41300 => Self::BodyTooLarge,
            42200 => Self::InvalidInput,
            42201 => Self::FailedPrecondition,
            42202 => Self::IdempotencyKeyReused,
            42203 => Self::InsufficientFunds,
            42204 => Self::WalletFrozen,
            42205 => Self::HoldSettled,
            42206 => Self::CurrencyMismatch,
            42207 => Self::WalletRequired,
            42208 => Self::QuoteExpired,
            42209 => Self::QuoteUsed,
            42210 => Self::Stale,
            42211 => Self::Rejected,
            42212 => Self::Permanent,
            42213 => Self::Undecodable,
            42214 => Self::Webhook,
            42900 => Self::RateLimited,
            50000 => Self::Internal,
            50200 => Self::UpstreamUnavailable,
            50300 => Self::Transient,
            50301 => Self::Unavailable,
            50400 => Self::UpstreamTimeout,
            _ => return None,
        })
    }
}

#[derive(Debug)]
pub struct AppError {
    code: ErrorCode,
    message: String,
    fields: Option<BTreeMap<String, String>>,
    source: Option<Box<dyn Error + Send + Sync>>,
}

impl AppError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            fields: None,
            source: None,
        }
    }

    pub fn not_found() -> Self {
        Self::from(ErrorCode::NotFound)
    }

    pub fn not_found_message(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    pub fn conflict() -> Self {
        Self::from(ErrorCode::Conflict)
    }

    pub fn unauthenticated() -> Self {
        Self::from(ErrorCode::Unauthenticated)
    }

    pub fn forbidden() -> Self {
        Self::from(ErrorCode::Forbidden)
    }

    pub fn validation(fields: BTreeMap<String, String>) -> Self {
        let message = format!(
            "invalid input: {}",
            fields.keys().cloned().collect::<Vec<_>>().join(", ")
        );
        Self::validation_with_message(fields, message)
    }

    pub fn validation_with_message(
        fields: BTreeMap<String, String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: ErrorCode::InvalidInput,
            message: message.into(),
            fields: Some(fields),
            source: None,
        }
    }

    pub fn internal(source: impl Error + Send + Sync + 'static) -> Self {
        Self {
            code: ErrorCode::Internal,
            message: ErrorCode::Internal.message().to_owned(),
            fields: None,
            source: Some(Box::new(source)),
        }
    }

    pub fn context(mut self, context: impl fmt::Display) -> Self {
        self.message = format!("{context}: {}", self.message);
        self
    }

    pub fn detail(mut self, detail: impl fmt::Display) -> Self {
        self.message = format!("{}: {detail}", self.message);
        self
    }

    pub fn error_code(&self) -> ErrorCode {
        self.code
    }

    pub fn code(&self) -> i32 {
        self.code.code()
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn client_message(&self) -> &str {
        if self.is_internal() {
            "internal server error"
        } else {
            &self.message
        }
    }

    pub fn status(&self) -> u16 {
        self.code.status()
    }

    pub fn fields(&self) -> Option<&BTreeMap<String, String>> {
        self.fields.as_ref()
    }

    pub fn is_internal(&self) -> bool {
        self.code == ErrorCode::Internal
    }

    pub fn to_micro_error(&self, id: impl Into<String>) -> rust_micro::Error {
        let status = i32::from(self.status());
        let status_text = rust_micro::errors::status_text(status);
        let status_text = if status_text.is_empty() {
            http_status_text(self.status()).to_owned()
        } else {
            status_text
        };
        rust_micro::Error::new(id, status, self.client_message().to_owned(), status_text)
    }

    pub fn from_micro_error(error: rust_micro::Error) -> Self {
        let message = error.detail;
        match error.code {
            400 => Self::new(ErrorCode::BadRequest, message),
            401 => Self::new(ErrorCode::Unauthenticated, message),
            403 => Self::new(ErrorCode::Forbidden, message),
            404 => Self::new(ErrorCode::NotFound, message),
            409 => Self::new(ErrorCode::Conflict, message),
            413 => Self::new(ErrorCode::BodyTooLarge, message),
            422 => Self::new(ErrorCode::FailedPrecondition, message),
            429 => Self::new(ErrorCode::RateLimited, message),
            502 | 503 => Self::from(ErrorCode::UpstreamUnavailable),
            504 => Self::from(ErrorCode::UpstreamTimeout),
            _ => Self::internal(std::io::Error::other(message)),
        }
    }
}

impl From<ErrorCode> for AppError {
    fn from(code: ErrorCode) -> Self {
        Self::new(code, code.message())
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for AppError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn Error + 'static))
    }
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        Self::internal(error)
    }
}

/// Collects field problems and turns them into an error only when there are any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Validation {
    fields: BTreeMap<String, String>,
}

impl Validation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, field: impl Into<String>, problem: impl Into<String>) {
        self.fields.insert(field.into(), problem.into());
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    pub fn finish(&self) -> Option<AppError> {
        (!self.fields.is_empty()).then(|| AppError::validation(self.fields.clone()))
    }
}

fn http_status_text(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Request Entity Too Large",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Unknown Status",
    }
}
