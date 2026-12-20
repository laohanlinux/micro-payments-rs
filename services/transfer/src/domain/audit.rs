//! Audit log entries and opaque keyset cursors.

use base64::Engine as _;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;

use payments_shared::platform::errors::{AppError, Validation};

/// Filters for an audit log query.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub query: String,
    pub action: String,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
}

/// One recorded sensitive action.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub details: Value,
    pub client: String,
    pub request_id: String,
    pub trace_id: String,
}

/// One page of audit entries, newest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub next_cursor: Option<String>,
}

pub fn encode(at: DateTime<Utc>, id: i64) -> String {
    let raw = format!("{}\t{id}", at.to_rfc3339_opts(SecondsFormat::Nanos, true));
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

pub fn decode(cursor: &str) -> Result<(DateTime<Utc>, i64), AppError> {
    let invalid = || {
        let mut validation = Validation::new();
        validation.add("cursor", "is not a valid cursor");
        validation.finish().expect("a recorded field")
    };
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor.trim())
        .map_err(|_| invalid())?;
    let raw = String::from_utf8(bytes).map_err(|_| invalid())?;
    let (time, id) = raw.split_once('\t').ok_or_else(invalid)?;
    let at = DateTime::parse_from_rfc3339(time)
        .map_err(|_| invalid())?
        .with_timezone(&Utc);
    let id = id.parse::<i64>().map_err(|_| invalid())?;
    Ok((at, id))
}
