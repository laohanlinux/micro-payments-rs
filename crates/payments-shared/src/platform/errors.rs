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
    Request { status: u16, code: String },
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
        Self {
            kind: ErrorKind::Validation(fields),
            message,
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

    pub fn request(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Request {
                status,
                code: code.into(),
            },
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
        match &self.kind {
            ErrorKind::NotFound => 404,
            ErrorKind::Conflict => 409,
            ErrorKind::Unauthenticated => 401,
            ErrorKind::Forbidden => 403,
            ErrorKind::Validation(_) | ErrorKind::Rule { .. } => 422,
            ErrorKind::Request { status, .. } => *status,
            ErrorKind::Internal => 500,
        }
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

    fn plain(kind: ErrorKind, message: &str) -> Self {
        Self {
            kind,
            message: message.to_owned(),
            source: None,
        }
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
