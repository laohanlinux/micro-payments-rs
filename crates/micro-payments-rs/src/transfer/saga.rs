//! Driving transfers through the saga, one step at a time.

use std::{future::Future, sync::Arc, time::Duration};

use chrono::Utc;
use tokio::sync::Notify;

use tracing::Instrument as _;

use crate::{
    platform::{errors::AppError, request_context, telemetry},
    transfer::{
        model::{Step, Transfer, is_stale, rejection, rejection_reason},
        risk::Decision,
        screener::Screener,
        state::State,
        store::Store,
        wallet::Wallet,
    },
};

#[derive(Clone, Copy)]
enum Action {
    Hold,
    Capture,
    Release,
    TimedOut,
}

struct SagaStep {
    name: &'static str,
    action: Action,
    next: Option<State>,
    rejected: Option<State>,
}

fn saga(state: State) -> Option<SagaStep> {
    Some(match state {
        State::Pending => SagaStep {
            name: "hold",
            action: Action::Hold,
            next: Some(State::FundsHeld),
            rejected: Some(State::Failed),
        },
        State::InReview => SagaStep {
            name: "review",
            action: Action::TimedOut,
            next: None,
            rejected: Some(State::Compensating),
        },
        State::FundsHeld => SagaStep {
            name: "capture",
            action: Action::Capture,
            next: Some(State::Completed),
            rejected: Some(State::Compensating),
        },
        State::Compensating => SagaStep {
            name: "release",
            action: Action::Release,
            next: Some(State::Reversed),
            rejected: None,
        },
        State::Completed | State::Failed | State::Reversed => return None,
    })
}

/// Drives transfers through the saga, one step at a time. Any number can run:
/// claims and versions keep them out of each other's way.
pub struct Orchestrator {
    store: Store,
    wallet: Arc<dyn Wallet>,
    screener: Arc<dyn Screener>,
    wake: Arc<Notify>,
    /// Transfers per claim.
    pub batch_size: usize,
    /// How long a claim lasts: longer than any step.
    pub lease: Duration,
    pub poll: Duration,
    /// The first retry's delay.
    pub backoff: Duration,
}

impl Orchestrator {
    pub fn new(store: Store, wallet: Arc<dyn Wallet>, screener: Arc<dyn Screener>) -> Self {
        Self {
            store,
            wallet,
            screener,
            wake: Arc::new(Notify::new()),
            batch_size: 10,
            lease: Duration::from_secs(10),
            poll: Duration::from_secs(1),
            backoff: Duration::from_secs(1),
        }
    }

    /// Tells `run` there's a new transfer, without waiting for a poll.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// A callback that wakes this orchestrator, for the HTTP handler.
    pub fn wake_callback(self: &Arc<Self>) -> Arc<dyn Fn() + Send + Sync> {
        let this = Arc::clone(self);
        Arc::new(move || this.wake())
    }

    /// Claims due transfers and runs their next step, until the future
    /// completes.
    pub async fn run_until<F: Future<Output = ()>>(&self, shutdown: F) {
        tracing::info!(
            lease_ms = self.lease.as_millis() as u64,
            "orchestrator started"
        );
        tokio::pin!(shutdown);
        loop {
            match self.run_once().await {
                Ok(n) if n > 0 => continue,
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "claim transfers");
                }
            }
            tokio::select! {
                _ = &mut shutdown => break,
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(self.poll) => {}
            }
        }
    }

    /// Runs until cancelled by dropping the task.
    pub async fn run(&self) {
        self.run_until(std::future::pending()).await;
    }

    /// Runs one step of each transfer in a claimed batch.
    pub async fn run_once(&self) -> Result<usize, AppError> {
        let batch = self.store.claim(self.batch_size, self.lease).await?;
        let count = batch.len();
        for transfer in batch {
            self.step(transfer).await;
        }
        Ok(count)
    }

    /// Runs `transfer`'s next step, and moves it on, or schedules a retry.
    /// The step continues the trace of the request that created the transfer.
    async fn step(&self, transfer: Transfer) {
        let carrier = telemetry::carrier_from_value(&transfer.trace_context);
        let parent = telemetry::extract(&carrier);
        let context = request_context::from_trace(parent, String::new(), String::new());
        let trace_id = context
            .trace
            .as_ref()
            .map(|trace| trace.trace_id_hex())
            .unwrap_or_default();
        let step_name = saga(transfer.state).map(|step| step.name).unwrap_or("none");
        let trace = context
            .trace
            .clone()
            .unwrap_or_else(|| telemetry::SpanContext::new(telemetry::should_sample()));
        let mut telemetry_span = telemetry::Span::start(
            format!("saga {step_name}"),
            telemetry::SpanKind::Internal,
            &trace,
            context.parent_span_id,
        )
        .attribute("transfer.id", transfer.id.to_string())
        .attribute("saga.step", step_name.to_owned());
        let span = tracing::info_span!(
            "saga_step",
            transfer = %transfer.id,
            step = step_name,
            trace_id = %trace_id
        );
        let succeeded =
            request_context::scope(context, self.step_inner(transfer).instrument(span)).await;
        if succeeded {
            telemetry_span.set_status(telemetry::SpanStatus::Ok);
        } else {
            telemetry_span.set_status(telemetry::SpanStatus::Error(
                "saga step failed or will retry".to_owned(),
            ));
        }
        telemetry_span.finish();
    }

    async fn step_inner(&self, mut transfer: Transfer) -> bool {
        let Some(step) = saga(transfer.state) else {
            return true;
        };
        let name = step.name;
        let outcome: Result<Option<State>, AppError> = async {
            let next = self.screen(&transfer, step.next).await?;
            match step.action {
                Action::Hold => self.wallet.hold(&transfer).await?,
                Action::Capture => self.wallet.capture(&transfer).await?,
                Action::Release => self.wallet.release(&transfer).await?,
                Action::TimedOut => return Err(rejection("review_timed_out")),
            }
            Ok(next)
        }
        .await;

        match outcome {
            Ok(Some(next)) => {
                match self
                    .store
                    .advance(&transfer, next, &Step::new(name, "succeeded", ""))
                    .await
                {
                    Ok(moved) => {
                        tracing::info!(
                            transfer = %moved.id,
                            step = name,
                            state = %moved.state,
                            "step succeeded"
                        );
                        true
                    }
                    Err(error) if is_stale(&error) => {
                        tracing::info!(transfer = %transfer.id, step = name, "transfer moved on without us");
                        true
                    }
                    Err(error) => {
                        tracing::error!(transfer = %transfer.id, step = name, %error, "record step");
                        false
                    }
                }
            }
            Ok(None) => {
                tracing::error!(transfer = %transfer.id, step = name, "step produced no next state");
                false
            }
            Err(error) => {
                if let Some(reason) = rejection_reason(&error).map(str::to_owned)
                    && let Some(rejected) = step.rejected
                {
                    transfer.failure_reason = reason.clone();
                    return match self
                        .store
                        .advance(&transfer, rejected, &Step::new(name, "rejected", &reason))
                        .await
                    {
                        Ok(moved) => {
                            tracing::warn!(
                                transfer = %moved.id,
                                step = name,
                                reason = %moved.failure_reason,
                                state = %moved.state,
                                "step rejected"
                            );
                            true
                        }
                        Err(error) if is_stale(&error) => {
                            tracing::info!(transfer = %transfer.id, step = name, "transfer moved on without us");
                            true
                        }
                        Err(error) => {
                            tracing::error!(transfer = %transfer.id, step = name, %error, "record step");
                            false
                        }
                    };
                }
                crate::transfer::metrics::step_retry(name);
                let delay = self.backoff(transfer.attempts);
                tracing::warn!(
                    transfer = %transfer.id,
                    step = name,
                    attempt = transfer.attempts + 1,
                    in_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                    %error,
                    "step failed, retrying"
                );
                let detail = error.to_string();
                let retry_at = Utc::now()
                    + chrono::Duration::from_std(delay)
                        .unwrap_or_else(|_| chrono::Duration::seconds(1));
                if let Err(error) = self
                    .store
                    .retry(&transfer, &Step::new(name, "failed", detail), retry_at)
                    .await
                {
                    if is_stale(&error) {
                        tracing::info!(transfer = %transfer.id, step = name, "transfer moved on without us");
                    } else {
                        tracing::error!(transfer = %transfer.id, step = name, %error, "record step");
                    }
                }
                false
            }
        }
    }

    /// Asks about a pending transfer before any money moves, and records the
    /// answer. A deny is a rejection; a review holds the money and waits.
    async fn screen(
        &self,
        transfer: &Transfer,
        next: Option<State>,
    ) -> Result<Option<State>, AppError> {
        if transfer.state != State::Pending {
            return Ok(next);
        }
        let assessment = self.screener.screen(transfer).await?;
        self.store.decide(transfer.id, &assessment).await?;
        crate::transfer::metrics::risk_decision(assessment.decision);
        match assessment.decision {
            Decision::Deny => Err(rejection("risk_declined")),
            Decision::Review => Ok(Some(State::InReview)),
            Decision::Allow => Ok(next),
        }
    }

    /// Doubles with each attempt, up to a minute, with jitter.
    pub fn backoff(&self, attempts: i32) -> Duration {
        let shift = u32::try_from(attempts.clamp(0, 16)).unwrap_or(0);
        let base_ms = u64::try_from(self.backoff.as_millis()).unwrap_or(u64::MAX);
        let delay_ms = base_ms.saturating_mul(1_u64 << shift).min(60_000);
        let half = delay_ms / 2;
        let jitter = if half > 0 {
            rand::Rng::random_range(&mut rand::rng(), 0..=half)
        } else {
            0
        };
        Duration::from_millis(half + jitter)
    }
}
