//! Typed service configuration read from environment variables.

use std::{fmt, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Text,
    Json,
}

/// Reads typed values from environment variables, collecting every problem
/// instead of stopping at the first.
pub struct Env<F> {
    lookup: F,
    problems: Vec<String>,
}

impl<F: Fn(&str) -> Option<String>> Env<F> {
    pub fn new(lookup: F) -> Self {
        Self {
            lookup,
            problems: Vec::new(),
        }
    }

    fn get(&self, key: &str) -> Option<String> {
        let value = (self.lookup)(key)?;
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_owned())
    }

    pub fn invalid(&mut self, key: &str, problem: &str) {
        self.problems.push(format!("{key}: {problem}"));
    }

    pub fn error(&self) -> Option<ConfigError> {
        (!self.problems.is_empty()).then(|| ConfigError {
            problems: self.problems.clone(),
        })
    }

    pub fn finish(self) -> Result<(), ConfigError> {
        if self.problems.is_empty() {
            Ok(())
        } else {
            Err(ConfigError {
                problems: self.problems,
            })
        }
    }

    pub fn string(&self, key: &str, default: &str) -> String {
        self.get(key).unwrap_or_else(|| default.to_owned())
    }

    pub fn required(&mut self, key: &str) -> String {
        match self.get(key) {
            Some(value) => value,
            None => {
                self.invalid(key, "required, but not set");
                String::new()
            }
        }
    }

    pub fn one_of(&mut self, key: &str, default: &str, allowed: &[&str]) -> String {
        let value = self.string(key, default);
        if !allowed.contains(&value.as_str()) {
            self.invalid(
                key,
                &format!("{value:?} is not one of {}", allowed.join(", ")),
            );
        }
        value
    }

    pub fn parse<T>(
        &mut self,
        key: &str,
        default: T,
        parse: impl FnOnce(&str) -> Result<T, InvalidValue>,
    ) -> T {
        match self.get(key) {
            None => default,
            Some(value) => match parse(&value) {
                Ok(parsed) => parsed,
                Err(InvalidValue) => {
                    self.invalid(key, &format!("invalid value {value:?}"));
                    default
                }
            },
        }
    }

    pub fn int(&mut self, key: &str, default: i64) -> i64 {
        self.parse(key, default, |value| {
            value.parse().map_err(|_| InvalidValue)
        })
    }

    pub fn bool(&mut self, key: &str, default: bool) -> bool {
        self.parse(key, default, parse_bool)
    }

    pub fn duration(&mut self, key: &str, default: Duration) -> Duration {
        self.parse(key, default, parse_duration)
    }
}

impl Env<fn(&str) -> Option<String>> {
    pub fn from_env() -> Self {
        Self::new(|key| std::env::var(key).ok())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    problems: Vec<String>,
}

impl ConfigError {
    pub fn problems(&self) -> &[String] {
        &self.problems
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid configuration:\n  {}",
            self.problems.join("\n  ")
        )
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidValue;

impl fmt::Display for InvalidValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid value")
    }
}

impl std::error::Error for InvalidValue {}

/// Parses the values `strconv.ParseBool` accepts.
pub fn parse_bool(value: &str) -> Result<bool, InvalidValue> {
    match value {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Ok(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Ok(false),
        _ => Err(InvalidValue),
    }
}

/// Parses `time.ParseDuration` forms such as `5s`, `1m30s`, and `1.5h`.
/// Negative durations are rejected because [`Duration`] is unsigned.
pub fn parse_duration(value: &str) -> Result<Duration, InvalidValue> {
    let (negative, value) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value.strip_prefix('+').unwrap_or(value)),
    };
    if value == "0" {
        return Ok(Duration::ZERO);
    }
    if value.is_empty() {
        return Err(InvalidValue);
    }

    let bytes = value.as_bytes();
    let mut total: i128 = 0;
    let mut index = 0;
    while index < bytes.len() {
        let number_start = index;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            index += 1;
        }
        if index == number_start {
            return Err(InvalidValue);
        }
        let number = &value[number_start..index];

        let unit_start = index;
        while index < bytes.len() && !(bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            index += 1;
        }
        let unit = &value[unit_start..index];
        let unit_nanos = unit_nanos(unit)?;

        let number_nanos = segment_nanos(number)?;
        let segment = number_nanos
            .checked_mul(unit_nanos)
            .ok_or(InvalidValue)?
            .checked_div(1_000_000_000)
            .ok_or(InvalidValue)?;
        total = total.checked_add(segment).ok_or(InvalidValue)?;
    }

    if total < 0 || (negative && total != 0) {
        return Err(InvalidValue);
    }
    Ok(Duration::from_nanos(
        u64::try_from(total).map_err(|_| InvalidValue)?,
    ))
}

fn unit_nanos(unit: &str) -> Result<i128, InvalidValue> {
    Ok(match unit {
        "ns" => 1,
        "us" | "µs" | "μs" => 1_000,
        "ms" => 1_000_000,
        "s" => 1_000_000_000,
        "m" => 60_000_000_000,
        "h" => 3_600_000_000_000,
        _ => return Err(InvalidValue),
    })
}

/// A decimal number of nanoseconds, scaled by one billion; fractions beyond a
/// nanosecond are truncated, as Go does.
fn segment_nanos(number: &str) -> Result<i128, InvalidValue> {
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(InvalidValue);
    }

    let whole: i128 = whole.parse().map_err(|_| InvalidValue)?;
    let mut fractional: i128 = 0;
    let mut scale = 100_000_000_i128;
    for digit in fraction.bytes().take(9) {
        fractional += i128::from(digit - b'0') * scale;
        scale /= 10;
    }
    whole
        .checked_mul(1_000_000_000)
        .and_then(|whole| whole.checked_add(fractional))
        .ok_or(InvalidValue)
}
