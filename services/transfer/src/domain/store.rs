//! Transfers, their history, risk decisions, and transactional outbox events.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use payments_shared::{
    events::{self, transfer as transfer_events},
    money::Currency,
    platform::{errors::AppError, request_context},
};

use crate::{
    dao::{
        self as dbt, AdvanceTransferParams, ClaimTransfersParams, CreateTransferParams,
        GetTransferByKeyParams, InsertDecisionParams, InsertOutboxEventParams, InsertStepParams,
        PaidBeforeParams, RetryTransferParams, audit,
    },
    domain::{
        model::{Step, Transfer, Verdict, is_stale, not_in_review, stale, transfer_not_found},
        risk::{Assessment, Decision},
        state::State,
    },
};

/// Keeps transfers, their history and their events.
#[derive(Clone)]
pub struct Store {
    pool: PgPool,
    /// How long a transfer waits in review before it's rejected: nobody's
    /// money stays held forever.
    pub review_timeout: Duration,
}

impl Store {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            review_timeout: Duration::from_secs(24 * 60 * 60),
        }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Stores a pending transfer, once per idempotency key. If the key was
    /// used before, it returns that transfer, and `false`.
    pub async fn create(
        &self,
        mut params: CreateTransferParams,
    ) -> Result<(Transfer, bool), AppError> {
        // The saga runs later, in steps that continue this request's trace.
        params.trace_context = request_context::trace_carrier();
        let created = dbt::create_transfer(&self.pool, params.clone())
            .await
            .map_err(|error| AppError::internal(error).context("create transfer"))?;
        if let Some(row) = created {
            return Ok((Transfer::from_row(row)?, true));
        }
        let row = dbt::get_transfer_by_key(
            &self.pool,
            GetTransferByKeyParams {
                user_id: params.user_id,
                idempotency_key: params.idempotency_key,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("get transfer by key"))?
        .ok_or_else(|| {
            AppError::internal(std::io::Error::other(
                "transfer vanished after idempotency conflict",
            ))
        })?;
        Ok((Transfer::from_row(row)?, false))
    }

    /// Returns the transfer with the given ID.
    pub async fn get(&self, id: Uuid) -> Result<Transfer, AppError> {
        let row = dbt::get_transfer(&self.pool, id)
            .await
            .map_err(|error| AppError::internal(error).context(format!("get transfer {id}")))?
            .ok_or_else(transfer_not_found)?;
        Transfer::from_row(row)
    }

    /// Lists transfers waiting for review, oldest first.
    pub async fn list_review(
        &self,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<Transfer>, AppError> {
        let rows = dbt::list_review_transfers(&self.pool, after, limit)
            .await
            .map_err(|error| AppError::internal(error).context("list review transfers"))?;
        rows.into_iter().map(Transfer::from_row).collect()
    }

    /// Lists transfers newest first, optionally by state and user.
    pub async fn list_transfers(
        &self,
        state: Option<&str>,
        user_id: Option<Uuid>,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<Transfer>, AppError> {
        let rows = dbt::list_transfers(&self.pool, state.unwrap_or(""), user_id, after, limit)
            .await
            .map_err(|error| AppError::internal(error).context("list transfers"))?;
        rows.into_iter().map(Transfer::from_row).collect()
    }

    /// Returns the latest review reasons and decision time for each transfer.
    pub async fn latest_review_decisions(
        &self,
        transfer_ids: &[Uuid],
    ) -> Result<Vec<dbt::ReviewReason>, AppError> {
        if transfer_ids.is_empty() {
            return Ok(Vec::new());
        }
        dbt::latest_review_decisions(&self.pool, transfer_ids)
            .await
            .map_err(|error| AppError::internal(error).context("latest review decisions"))
    }

    /// Returns a transfer's risk decisions, oldest first.
    pub async fn risk_decisions(
        &self,
        transfer_id: Uuid,
    ) -> Result<Vec<dbt::RiskDecision>, AppError> {
        dbt::list_risk_decisions(&self.pool, transfer_id)
            .await
            .map_err(|error| AppError::internal(error).context("list risk decisions"))
    }

    /// Returns a transfer's saga steps, oldest first.
    pub async fn steps(&self, transfer_id: Uuid) -> Result<Vec<dbt::TransferStep>, AppError> {
        dbt::list_transfer_steps(&self.pool, transfer_id)
            .await
            .map_err(|error| AppError::internal(error).context("list transfer steps"))
    }

    /// Lists audit log entries, newest first.
    pub async fn list_audit(
        &self,
        filter: &crate::domain::audit::Filter,
        after: Option<(DateTime<Utc>, i64)>,
        limit: i64,
    ) -> Result<Vec<dbt::AuditLogRow>, AppError> {
        dbt::audit::list_audit(
            &self.pool,
            &filter.query,
            &filter.action,
            filter.from,
            filter.to,
            after,
            limit,
        )
        .await
        .map_err(|error| AppError::internal(error).context("list audit log"))
    }

    /// Returns the transfer a user created with `key`, and whether it exists.
    pub async fn get_by_key(&self, user: Uuid, key: &str) -> Result<Option<Transfer>, AppError> {
        let row = dbt::get_transfer_by_key(
            &self.pool,
            GetTransferByKeyParams {
                user_id: user,
                idempotency_key: key.to_owned(),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("get transfer by key"))?;
        row.map(Transfer::from_row).transpose()
    }

    /// Leases up to `n` due transfers to the caller, until `lease` runs out.
    pub async fn claim(&self, n: usize, lease: Duration) -> Result<Vec<Transfer>, AppError> {
        let lease_until = Utc::now()
            + chrono::Duration::from_std(lease).unwrap_or_else(|_| chrono::Duration::seconds(0));
        let rows = dbt::claim_transfers(
            &self.pool,
            ClaimTransfersParams {
                lease_until,
                batch_size: i32::try_from(n).unwrap_or(i32::MAX),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("claim transfers"))?;
        rows.into_iter().map(Transfer::from_row).collect()
    }

    /// Moves `transfer` to `next`, with its history, and an event if the saga
    /// is over or waits for a person, in one transaction. If it changed since
    /// we read it: `stale`.
    pub async fn advance(
        &self,
        transfer: &Transfer,
        next: State,
        step: &Step,
    ) -> Result<Transfer, AppError> {
        if !transfer.state.can_become(next) {
            return Err(AppError::internal(std::io::Error::other(format!(
                "transfer {}: {} can't become {next}",
                transfer.id, transfer.state
            ))));
        }
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| AppError::internal(error).context("begin advance"))?;
        let moved = self
            .advance_tx(
                &mut transaction,
                transfer,
                next,
                step,
                &transfer.failure_reason,
            )
            .await?;
        let Some(moved) = moved else {
            return Err(stale());
        };
        transaction
            .commit()
            .await
            .map_err(|error| AppError::internal(error).context("commit advance"))?;
        crate::metrics::finished(moved.state);
        Ok(moved)
    }

    async fn advance_tx(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        transfer: &Transfer,
        next: State,
        step: &Step,
        failure_reason: &str,
    ) -> Result<Option<Transfer>, AppError> {
        let wait_seconds = if next == State::InReview {
            self.review_timeout.as_secs_f64()
        } else {
            0.0
        };
        let row = dbt::advance_transfer(
            &mut **transaction,
            AdvanceTransferParams {
                next_state: next.as_str().to_owned(),
                failure_reason: failure_reason.to_owned(),
                wait_seconds,
                id: transfer.id,
                state: transfer.state.as_str().to_owned(),
                version: transfer.version,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("advance transfer"))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let moved = Transfer::from_row(row)?;
        dbt::insert_step(
            &mut **transaction,
            InsertStepParams {
                transfer_id: transfer.id,
                step: step.name.clone(),
                outcome: step.outcome.clone(),
                detail: step.detail.clone(),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("insert transfer step"))?;
        enqueue(&mut *transaction, &moved).await?;
        Ok(Some(moved))
    }

    /// Records a failed step, and schedules another try at `retry_at`.
    pub async fn retry(
        &self,
        transfer: &Transfer,
        step: &Step,
        retry_at: DateTime<Utc>,
    ) -> Result<(), AppError> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| AppError::internal(error).context("begin retry"))?;
        let updated = dbt::retry_transfer(
            &mut *transaction,
            RetryTransferParams {
                retry_at,
                id: transfer.id,
                version: transfer.version,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("retry transfer"))?;
        if updated == 0 {
            return Err(stale());
        }
        dbt::insert_step(
            &mut *transaction,
            InsertStepParams {
                transfer_id: transfer.id,
                step: step.name.clone(),
                outcome: step.outcome.clone(),
                detail: step.detail.clone(),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("insert transfer step"))?;
        transaction
            .commit()
            .await
            .map_err(|error| AppError::internal(error).context("commit retry"))?;
        Ok(())
    }

    /// Records the risk engine's assessment of transfer `id`.
    pub async fn decide(&self, id: Uuid, assessment: &Assessment) -> Result<(), AppError> {
        dbt::insert_decision(
            &self.pool,
            InsertDecisionParams {
                transfer_id: id,
                decision: assessment.decision.to_string(),
                reasons: assessment.reasons.clone(),
                decided_by: "risk engine".to_owned(),
                note: String::new(),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("insert risk decision"))
    }

    /// Reports whether `user` has ever paid `wallet`.
    pub async fn paid_before(&self, user: Uuid, wallet: Uuid) -> Result<bool, AppError> {
        dbt::paid_before(
            &self.pool,
            PaidBeforeParams {
                user_id: user,
                to_wallet_id: wallet,
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("paid before"))
    }

    /// Carries out `verdict` on `transfer`: approved, on to the capture;
    /// rejected, back to the sender. The verdict is recorded in the same
    /// transaction.
    pub async fn review(
        &self,
        transfer: &Transfer,
        verdict: Verdict,
    ) -> Result<Transfer, AppError> {
        if transfer.state != State::InReview {
            return Err(not_in_review());
        }
        let (next, outcome, decision) = if verdict.approve {
            (State::FundsHeld, "succeeded", "approve")
        } else {
            (State::Compensating, "rejected", "reject")
        };
        let failure_reason = if verdict.approve {
            transfer.failure_reason.clone()
        } else {
            "review_rejected".to_owned()
        };
        let step = Step::new("review", outcome, &verdict.note);

        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| AppError::internal(error).context("begin review"))?;
        let moved = self
            .advance_tx(&mut transaction, transfer, next, &step, &failure_reason)
            .await?;
        let Some(moved) = moved else {
            return Err(not_in_review());
        };
        dbt::insert_decision(
            &mut *transaction,
            InsertDecisionParams {
                transfer_id: transfer.id,
                decision: decision.to_owned(),
                reasons: Vec::new(),
                decided_by: verdict.reviewer.clone(),
                note: verdict.note.clone(),
            },
        )
        .await
        .map_err(|error| AppError::internal(error).context("insert review decision"))?;
        audit::record(
            &mut *transaction,
            audit::Event::new(
                verdict.reviewer.clone(),
                format!("transfer.{decision}"),
                transfer.id.to_string(),
                json!({
                    "note": verdict.note,
                    "amount": transfer.amount,
                    "currency": transfer.currency,
                    "user_id": transfer.user_id,
                }),
            ),
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(|error| AppError::internal(error).context("commit review"))?;
        Ok(moved)
    }
}

/// Writes `transfer`'s event to the outbox: when its saga is over, or when it
/// waits for a person. The other states have none.
async fn enqueue(executor: &mut sqlx::PgConnection, transfer: &Transfer) -> Result<(), AppError> {
    let event_type = match transfer.state {
        State::Completed => transfer_events::COMPLETED,
        State::Failed | State::Reversed => transfer_events::FAILED,
        State::InReview => transfer_events::REVIEW_REQUIRED,
        _ => return Ok(()),
    };
    let currency = Currency::try_from(transfer.currency.as_str())
        .map_err(|error| AppError::internal(std::io::Error::other(error.to_string())))?;
    let event = events::Event::new(
        event_type,
        transfer.id,
        transfer_events::Transfer {
            id: transfer.id,
            user_id: transfer.user_id,
            from_wallet_id: transfer.from,
            to_wallet_id: transfer.to,
            amount: transfer.amount,
            currency,
            state: transfer.state.as_str().to_owned(),
            failure_reason: transfer.failure_reason.clone(),
        },
    );
    let payload = serde_json::to_string(&event).map_err(AppError::internal)?;
    dbt::insert_outbox_event(
        executor,
        InsertOutboxEventParams {
            event_id: event.id,
            subject: transfer_events::subject(event_type),
            payload,
            trace_context: request_context::trace_carrier(),
        },
    )
    .await
    .map_err(|error| AppError::internal(error).context(format!("enqueue event {event_type}")))
}

#[allow(dead_code)]
fn _assert_decision(_: Decision) {}

#[allow(dead_code)]
fn _assert_stale(error: &AppError) -> bool {
    is_stale(error)
}
