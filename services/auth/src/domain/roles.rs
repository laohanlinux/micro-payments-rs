//! Role validation and canonical ordering for the auth API.

use std::collections::BTreeSet;

use payments_shared::platform::{
    authn::Role,
    errors::{AppError, Validation},
};

pub const DEFAULT_LIST_LIMIT: i64 = 20;
pub const MAX_LIST_LIMIT: i64 = 100;

/// Rejects unknown role names, removes duplicates, and orders roles canonically.
pub fn normalize(input: &[String]) -> Result<Vec<String>, AppError> {
    let mut roles = BTreeSet::new();
    let mut validation = Validation::new();
    for value in input {
        match Role::parse(value) {
            Some(role) => {
                roles.insert(role);
            }
            None => {
                validation.add(
                    "roles",
                    format!("unknown role {value:?}; allowed: admin, reviewer"),
                );
            }
        }
    }
    if let Some(error) = validation.finish() {
        return Err(error);
    }
    Ok(roles
        .into_iter()
        .map(|role| role.as_str().to_owned())
        .collect())
}

/// Zero means the default; values outside 1..=100 are refused.
pub fn page_limit(limit: i64) -> Result<i64, AppError> {
    match limit {
        0 => Ok(DEFAULT_LIST_LIMIT),
        1..=MAX_LIST_LIMIT => Ok(limit),
        _ => {
            let mut validation = Validation::new();
            validation.add("limit", "must be between 1 and 100");
            Err(validation.finish().expect("a recorded field"))
        }
    }
}
