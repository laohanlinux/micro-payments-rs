//! Opaque keyset cursors for the review queue.

use base64::Engine as _;
use chrono::{DateTime, SecondsFormat, Utc};
use uuid::Uuid;

use payments_shared::platform::errors::{AppError, Validation};

pub const DEFAULT_LIMIT: i64 = 20;
pub const MAX_LIMIT: i64 = 100;

pub fn page_limit(limit: i64) -> Result<i64, AppError> {
    match limit {
        0 => Ok(DEFAULT_LIMIT),
        1..=MAX_LIMIT => Ok(limit),
        _ => {
            let mut validation = Validation::new();
            validation.add("limit", "must be between 1 and 100");
            Err(validation.finish().expect("a recorded field"))
        }
    }
}

pub fn encode(updated_at: DateTime<Utc>, id: Uuid) -> String {
    let raw = format!(
        "{}\t{id}",
        updated_at.to_rfc3339_opts(SecondsFormat::Nanos, true)
    );
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

pub fn decode(cursor: &str) -> Result<(DateTime<Utc>, Uuid), AppError> {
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
    let updated_at = DateTime::parse_from_rfc3339(time)
        .map_err(|_| invalid())?
        .with_timezone(&Utc);
    let id = Uuid::parse_str(id).map_err(|_| invalid())?;
    Ok((updated_at, id))
}
