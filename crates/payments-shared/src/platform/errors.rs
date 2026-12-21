//! Errors shared by every service: what went wrong, not how to report it.

use std::{collections::BTreeMap, error::Error, fmt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorKind {
    NotFound,
    Conflict,
    Unauthenticated,
    Forbidden,
    Validation(BTreeMap<String, String>),
    Rule { code: String, message: String },
    Request { code: String },
    Internal,
}

#[derive(Debug)]
pub struct AppError {
    kind: ErrorKind,
    message: String,
    source: Option<Box<dyn Error + Send + Sync>>,
}

impl AppError {
    pub fn not_found() -> Self {
        Self::plain(ErrorKind::NotFound, "not found")
    }

    pub fn not_found_message(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::NotFound,
            message: message.into(),
            source: None,
        }
    }

    pub fn conflict() -> Self {
        Self::plain(ErrorKind::Conflict, "conflict")
    }

    pub fn unauthenticated() -> Self {
        Self::plain(ErrorKind::Unauthenticated, "unauthenticated")
    }

    pub fn forbidden() -> Self {
        Self::plain(ErrorKind::Forbidden, "forbidden")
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
            kind: ErrorKind::Validation(fields),
            message: message.into(),
            source: None,
        }
    }

    pub fn rule(code: impl Into<String>, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            kind: ErrorKind::Rule {
                code: code.into(),
                message: message.clone(),
            },
            message,
            source: None,
        }
    }

    pub fn request(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Request { code: code.into() },
            message: message.into(),
            source: None,
        }
    }

    pub fn internal(source: impl Error + Send + Sync + 'static) -> Self {
        Self {
            kind: ErrorKind::Internal,
            message: "internal error".to_owned(),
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

    pub fn kind(&self) -> &ErrorKind {
        &self.kind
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

    pub fn code(&self) -> &str {
        match &self.kind {
            ErrorKind::NotFound => "not_found",
            ErrorKind::Conflict => "conflict",
            ErrorKind::Unauthenticated => "unauthenticated",
            ErrorKind::Forbidden => "forbidden",
            ErrorKind::Validation(_) => "invalid_input",
            ErrorKind::Rule { code, .. } | ErrorKind::Request { code, .. } => code,
            ErrorKind::Internal => "internal",
        }
    }

    pub fn status(&self) -> u16 {
        status_for_code(self.code()).unwrap_or(500)
    }

    pub fn fields(&self) -> Option<&BTreeMap<String, String>> {
        match &self.kind {
            ErrorKind::Validation(fields) => Some(fields),
            _ => None,
        }
    }

    pub fn is_internal(&self) -> bool {
        matches!(self.kind, ErrorKind::Internal)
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
            400 => Self::request("bad_request", message),
            401 => Self::request("unauthenticated", message),
            403 => Self::request("forbidden", message),
            404 => Self::request("not_found", message),
            409 => Self::request("conflict", message),
            413 => Self::request("body_too_large", message),
            422 => Self::request("failed_precondition", message),
            429 => Self::request("rate_limited", message),
            502 | 503 => Self::request(
                "upstream_unavailable",
                "the service is unavailable, try again later",
            ),
            504 => Self::request("upstream_timeout", "the service took too long to answer"),
            _ => Self::internal(std::io::Error::other(message)),
        }
    }

    fn plain(kind: ErrorKind, message: &str) -> Self {
        Self {
            kind,
            message: message.to_owned(),
            source: None,
        }
    }
}

/// The one place an RPC error code gets its HTTP status.
pub fn status_for_code(code: &str) -> Option<u16> {
    Some(match code {
        "bad_request" | "idempotency_key_required" => 400,
        "unauthenticated" => 401,
        "forbidden" => 403,
        "not_found" => 404,
        "conflict" | "request_in_progress" => 409,
        "body_too_large" => 413,
        "invalid_input"
        | "failed_precondition"
        | "idempotency_key_reused"
        | "insufficient_funds"
        | "wallet_frozen"
        | "hold_settled"
        | "currency_mismatch"
        | "wallet_required"
        | "quote_expired"
        | "quote_used"
        | "stale"
        | "rejected"
        | "permanent"
        | "undecodable"
        | "webhook" => 422,
        "rate_limited" => 429,
        "internal" => 500,
        "upstream_unavailable" => 502,
        "transient" | "unavailable" => 503,
        "upstream_timeout" => 504,
        _ => return None,
    })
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
