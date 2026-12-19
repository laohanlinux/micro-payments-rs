//! How the wallet converts: rates, how long a quote holds, and our fee.

use std::{sync::Arc, time::Duration};

use micro_payments_rs::money::Provider;

#[derive(Clone)]
pub struct Fx {
    pub rates: Arc<dyn Provider>,
    pub quote_ttl: Duration,
    pub fee_bps: i64,
}
