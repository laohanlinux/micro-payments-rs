//! Prometheus counters for transfers: finished sagas, retried steps, and risk
//! decisions. Every series starts at zero.

use std::sync::{Arc, OnceLock};

use micro_payments_rs::platform::metrics::{CounterVec, counter_vec};

use crate::domain::{risk::Decision, state::State};

struct Counters {
    finished: Arc<CounterVec>,
    retries: Arc<CounterVec>,
    decisions: Arc<CounterVec>,
}

fn counters() -> &'static Counters {
    static COUNTERS: OnceLock<Counters> = OnceLock::new();
    COUNTERS.get_or_init(|| {
        let finished = counter_vec(
            "transfers_finished_total",
            "Transfers that reached a final state: completed, failed or reversed.",
            &["state"],
        );
        for state in ["completed", "failed", "reversed"] {
            finished.ensure(&[state]);
        }
        let retries = counter_vec(
            "transfer_step_retries_total",
            "Saga steps that failed, and will be tried again, by step.",
            &["step"],
        );
        for step in ["hold", "review", "capture", "release"] {
            retries.ensure(&[step]);
        }
        let decisions = counter_vec(
            "risk_decisions_total",
            "Transfers the risk engine allowed, sent to review, or denied.",
            &["decision"],
        );
        for decision in ["allow", "review", "deny"] {
            decisions.ensure(&[decision]);
        }
        Counters {
            finished,
            retries,
            decisions,
        }
    })
}

pub fn finished(state: State) {
    if state.is_final() {
        counters().finished.inc(&[state.as_str()]);
    }
}

pub fn step_retry(step: &str) {
    counters().retries.inc(&[step]);
}

pub fn risk_decision(decision: Decision) {
    counters().decisions.inc(&[decision.as_str()]);
}
