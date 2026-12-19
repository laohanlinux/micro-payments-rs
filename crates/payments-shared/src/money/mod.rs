//! Money, exact exchange rates, and conversion arithmetic.

mod amount;
mod currency;
mod fx;
pub mod provider;
mod rate;

pub use amount::{Money, MoneyError};
pub use currency::{Currency, CurrencyError};
pub use fx::{FxError, Rounding, convert, cost, fee, format};
pub use provider::{Provider, ProviderError, Static, dev_rates};
pub use rate::{Rate, RateError};
