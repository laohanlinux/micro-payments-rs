//! Money, exact exchange rates, and conversion arithmetic.

mod amount;
mod currency;
mod format;
mod fx;
pub mod provider;
mod rate;

pub use amount::{Money, MoneyError};
pub use currency::{Currency, CurrencyError};
pub use format::{MoneyFormatError, format, format_minor_units};
pub use fx::{FxError, Rounding, convert, cost, fee};
pub use provider::{Provider, ProviderError, Static, dev_rates};
pub use rate::{Rate, RateError};
