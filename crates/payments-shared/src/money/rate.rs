use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use thiserror::Error;

pub const RATE_DECIMALS: usize = 10;
const SCALE: i64 = 10_000_000_000;

/// An exact decimal exchange rate: a whole number of ten-billionths.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Rate(i64);

impl Rate {
    pub fn parse(input: &str) -> Result<Self, RateError> {
        let (whole, fraction) = input.split_once('.').unwrap_or((input, ""));
        if whole.is_empty()
            || fraction.len() > RATE_DECIMALS
            || !whole.bytes().all(|byte| byte.is_ascii_digit())
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(RateError(input.to_owned()));
        }

        let mut scaled = String::with_capacity(whole.len() + RATE_DECIMALS);
        scaled.push_str(whole);
        scaled.push_str(fraction);
        scaled.push_str(&"0".repeat(RATE_DECIMALS - fraction.len()));

        let scaled = scaled
            .parse::<i64>()
            .map_err(|_| RateError(input.to_owned()))?;
        if scaled == 0 {
            return Err(RateError(input.to_owned()));
        }

        Ok(Self(scaled))
    }

    pub const fn scaled(self) -> i64 {
        self.0
    }
}

impl FromStr for Rate {
    type Err = RateError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl TryFrom<i64> for Rate {
    type Error = RateError;

    fn try_from(scaled: i64) -> Result<Self, Self::Error> {
        if scaled <= 0 {
            return Err(RateError(scaled.to_string()));
        }
        Ok(Self(scaled))
    }
}

impl From<Rate> for i64 {
    fn from(rate: Rate) -> Self {
        rate.scaled()
    }
}

impl fmt::Display for Rate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.0 / SCALE;
        let fraction = self.0 % SCALE;
        if fraction == 0 {
            return write!(formatter, "{whole}");
        }

        let fraction = format!("{fraction:0width$}", width = RATE_DECIMALS);
        write!(formatter, "{whole}.{}", fraction.trim_end_matches('0'))
    }
}

impl Serialize for Rate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Rate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(D::Error::custom)
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
#[error("invalid exchange rate {0:?}")]
pub struct RateError(String);
