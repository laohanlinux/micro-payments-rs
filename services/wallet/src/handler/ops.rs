//! Wallet ops HTTP API: the internal ledger trial balance report.

use std::{collections::HashMap, sync::Arc};

use axum::{
    Router,
    extract::{Query, State},
    response::Response,
    routing::get,
};
use chrono::{NaiveDate, TimeZone as _, Utc};

use micro_payments_rs::{
    money::{Currency, Money as FxMoney, format as fx_format},
    platform::{
        errors::{AppError, Validation},
        http::{csv_response, error_response},
        mtls,
    },
};

use crate::domain::Service;

/// Builds the ops routes, reachable only over mTLS by `ops`.
pub fn router(service: Service) -> Router {
    let internal = Router::new()
        .route("/internal/trial-balance.csv", get(trial_balance))
        .with_state(Arc::new(service));
    mtls::allow_router(internal, &["ops"])
}

async fn trial_balance(
    State(service): State<Arc<Service>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let mut validation = Validation::new();
    let day = match query.get("date").map(String::as_str) {
        Some(value) => match parse_date(value) {
            Some(date) => date,
            None => {
                validation.add("date", "must be a date, like 2026-11-30");
                return error_response(&validation.finish().expect("a recorded field"), None);
            }
        },
        None => {
            validation.add("date", "must be a date, like 2026-11-30");
            return error_response(&validation.finish().expect("a recorded field"), None);
        }
    };

    let before = midnight(day) + chrono::Duration::days(1);
    let rows = match service.trial_balance(before).await {
        Ok(rows) => rows,
        Err(error) => return error_response(&error, None),
    };
    let mut records = vec![
        ["currency", "account", "debits", "credits", "balance"]
            .iter()
            .map(|field| (*field).to_owned())
            .collect::<Vec<_>>(),
    ];
    for row in rows {
        let mut record = vec![row.currency.clone(), row.account.clone()];
        for amount in [row.debits, row.credits, row.debits - row.credits] {
            match formatted(amount, &row.currency) {
                Ok(value) => record.push(value),
                Err(error) => return error_response(&error, None),
            }
        }
        records.push(record);
    }
    csv_response(records, &format!("trial-balance-{day}.csv"))
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

fn midnight(date: NaiveDate) -> chrono::DateTime<Utc> {
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight is a valid time"))
}

fn formatted(amount: i64, currency: &str) -> Result<String, AppError> {
    let currency = Currency::try_from(currency)
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
    fx_format(FxMoney::new(amount, currency))
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))
}
