//! `transfer.v1.TransferService` gRPC handler: maps each RPC method to the
//! domain.

use std::sync::Arc;

use rust_micro::Context;
use uuid::Uuid;

use payments_shared::{
    platform::{
        authn::{Role, Verifier},
        errors::{AppError, Validation},
    },
    proto::generated::services::{TransferServiceService, register_transfer_service},
};

use super::common::{caller, finish, pb, replayed, scoped, timestamp};
use crate::domain::{
    State, audit,
    model::{DecisionRecord, StepRecord, Transfer, TransferDetail, Verdict, transfer_not_found},
    service::{CreateTransfer, Service},
};

pub use payments_shared::proto::generated::services::TransferServiceClient;

#[derive(Clone)]
pub struct TransferServiceHandler {
    service: Service,
    verifier: Arc<Verifier>,
}

/// Registers `TransferService` on a rust-micro server.
pub fn register(
    server: &rust_micro::server::Server,
    service: Service,
    verifier: Verifier,
) -> rust_micro::Result<()> {
    register_transfer_service(
        server,
        Arc::new(TransferServiceHandler {
            service,
            verifier: Arc::new(verifier),
        }),
    )
}

fn transfer_pb(transfer: &Transfer) -> pb::Transfer {
    pb::Transfer {
        id: transfer.id.to_string(),
        from_wallet_id: transfer.from.to_string(),
        to_wallet_id: transfer.to.to_string(),
        amount: transfer.amount,
        currency: transfer.currency.clone(),
        state: transfer.state.as_str().to_owned(),
        failure_reason: transfer.failure_reason.clone(),
        created_at: Some(timestamp(transfer.created_at)),
        updated_at: Some(timestamp(transfer.updated_at)),
    }
}

fn require_reviewer(user: &payments_shared::platform::authn::User) -> Result<(), AppError> {
    if user.has_role(Role::Reviewer) {
        Ok(())
    } else {
        Err(AppError::forbidden().detail("only a reviewer may do this"))
    }
}

fn require_admin(user: &payments_shared::platform::authn::User) -> Result<(), AppError> {
    if user.has_role(Role::Admin) {
        Ok(())
    } else {
        Err(AppError::forbidden().detail("only an admin may do this"))
    }
}

fn review_transfer_pb(item: crate::domain::ReviewTransfer) -> pb::ReviewTransfer {
    pb::ReviewTransfer {
        user_id: item.transfer.user_id.to_string(),
        transfer: Some(transfer_pb(&item.transfer)),
        risk_reasons: item.risk_reasons,
        review_requested_at: Some(timestamp(item.review_requested_at)),
    }
}

fn decision_pb(decision: DecisionRecord) -> pb::RiskDecision {
    pb::RiskDecision {
        decision: decision.decision,
        reasons: decision.reasons,
        decided_by: decision.decided_by,
        note: decision.note,
        created_at: Some(timestamp(decision.created_at)),
    }
}

fn step_pb(step: StepRecord) -> pb::TransferStep {
    pb::TransferStep {
        step: step.step,
        outcome: step.outcome,
        detail: step.detail,
        created_at: Some(timestamp(step.created_at)),
    }
}

fn detail_pb(detail: TransferDetail) -> pb::ReviewTransferDetail {
    pb::ReviewTransferDetail {
        user_id: detail.transfer.user_id.to_string(),
        transfer: Some(transfer_pb(&detail.transfer)),
        risk_reasons: detail.risk_reasons,
        review_requested_at: Some(timestamp(detail.review_requested_at)),
        risk_decisions: detail.risk_decisions.into_iter().map(decision_pb).collect(),
        steps: detail.steps.into_iter().map(step_pb).collect(),
    }
}

fn audit_entry_pb(entry: audit::Entry) -> Result<pb::AuditLogEntry, AppError> {
    let details = serde_json::to_string(&entry.details)
        .map_err(|error| AppError::internal(error).context("encode audit details"))?;
    Ok(pb::AuditLogEntry {
        id: entry.id,
        at: Some(timestamp(entry.at)),
        actor: entry.actor,
        action: entry.action,
        target: entry.target,
        details,
        client: entry.client,
        request_id: entry.request_id,
        trace_id: entry.trace_id,
    })
}

fn datetime_from_pb(
    value: Option<prost_types::Timestamp>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    let value = value?;
    let nanos = u32::try_from(value.nanos).ok()?;
    chrono::DateTime::from_timestamp(value.seconds, nanos)
}

impl TransferServiceHandler {
    async fn review(
        &self,
        ctx: &Context,
        method: &'static str,
        transfer_id: &str,
        note: &str,
        approve: bool,
    ) -> Result<pb::Transfer, AppError> {
        scoped(ctx, method, async {
            let user = caller(ctx, &self.verifier)?;
            require_reviewer(&user)?;
            let mut validation = Validation::new();
            if note.is_empty() {
                validation.add("note", "is required: say why");
            }
            if let Some(error) = validation.finish() {
                return Err(error);
            }
            let id = Uuid::parse_str(transfer_id).map_err(|_| transfer_not_found())?;
            let moved = self
                .service
                .review(
                    id,
                    Verdict {
                        approve,
                        reviewer: user.id.to_string(),
                        note: note.to_owned(),
                    },
                )
                .await?;
            Ok(transfer_pb(&moved))
        })
        .await
    }
}

#[rust_micro::async_trait]
impl TransferServiceService for TransferServiceHandler {
    async fn create_transfer(
        &self,
        ctx: Context,
        request: pb::CreateTransferRequest,
    ) -> rust_micro::Result<pb::CreateTransferResponse> {
        finish(
            scoped(&ctx, "/transfer.v1.TransferService/CreateTransfer", async {
                let user = caller(&ctx, &self.verifier)?;
                let (transfer, was_replayed) = self
                    .service
                    .create(
                        user.id,
                        &request.idempotency_key,
                        CreateTransfer {
                            from: request.from_wallet_id,
                            to: request.to_wallet_id,
                            amount: request.amount,
                            currency: request.currency,
                        },
                    )
                    .await?;
                replayed(&ctx, was_replayed);
                Ok(pb::CreateTransferResponse {
                    transfer: Some(transfer_pb(&transfer)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn get_transfer(
        &self,
        ctx: Context,
        request: pb::GetTransferRequest,
    ) -> rust_micro::Result<pb::GetTransferResponse> {
        finish(
            scoped(&ctx, "/transfer.v1.TransferService/GetTransfer", async {
                let user = caller(&ctx, &self.verifier)?;
                let id = Uuid::parse_str(&request.transfer_id).map_err(|_| transfer_not_found())?;
                let transfer = self.service.get(user.id, id).await?;
                Ok(pb::GetTransferResponse {
                    transfer: Some(transfer_pb(&transfer)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn approve_transfer(
        &self,
        ctx: Context,
        request: pb::ApproveTransferRequest,
    ) -> rust_micro::Result<pb::ApproveTransferResponse> {
        finish(
            self.review(
                &ctx,
                "/transfer.v1.TransferService/ApproveTransfer",
                &request.transfer_id,
                &request.note,
                true,
            )
            .await
            .map(|transfer| pb::ApproveTransferResponse {
                transfer: Some(transfer),
                result: None,
            }),
        )
    }

    async fn reject_transfer(
        &self,
        ctx: Context,
        request: pb::RejectTransferRequest,
    ) -> rust_micro::Result<pb::RejectTransferResponse> {
        finish(
            self.review(
                &ctx,
                "/transfer.v1.TransferService/RejectTransfer",
                &request.transfer_id,
                &request.note,
                false,
            )
            .await
            .map(|transfer| pb::RejectTransferResponse {
                transfer: Some(transfer),
                result: None,
            }),
        )
    }

    async fn list_review_transfers(
        &self,
        ctx: Context,
        request: pb::ListReviewTransfersRequest,
    ) -> rust_micro::Result<pb::ListReviewTransfersResponse> {
        finish(
            scoped(
                &ctx,
                "/transfer.v1.TransferService/ListReviewTransfers",
                async {
                    let user = caller(&ctx, &self.verifier)?;
                    require_reviewer(&user)?;
                    let cursor =
                        (!request.cursor.trim().is_empty()).then_some(request.cursor.as_str());
                    let page = self
                        .service
                        .list_review(cursor, i64::from(request.limit))
                        .await?;
                    Ok(pb::ListReviewTransfersResponse {
                        transfers: page.transfers.into_iter().map(review_transfer_pb).collect(),
                        next_cursor: page.next_cursor.unwrap_or_default(),
                        result: None,
                    })
                },
            )
            .await,
        )
    }

    async fn list_transfers(
        &self,
        ctx: Context,
        request: pb::ListTransfersRequest,
    ) -> rust_micro::Result<pb::ListTransfersResponse> {
        finish(
            scoped(&ctx, "/transfer.v1.TransferService/ListTransfers", async {
                let user = caller(&ctx, &self.verifier)?;
                require_reviewer(&user)?;
                let state_value = request.state.trim();
                let user_value = request.user_id.trim();
                let mut validation = Validation::new();
                let state = if state_value.is_empty() {
                    None
                } else {
                    let parsed = State::parse(state_value);
                    if parsed.is_none() {
                        validation.add("state", "must be a known transfer state");
                    }
                    parsed
                };
                let user_id = if user_value.is_empty() {
                    None
                } else {
                    let parsed = Uuid::parse_str(user_value).ok();
                    if parsed.is_none() {
                        validation.add("user_id", "must be a user ID");
                    }
                    parsed
                };
                if let Some(error) = validation.finish() {
                    return Err(error);
                }
                let cursor = (!request.cursor.trim().is_empty()).then_some(request.cursor.as_str());
                let page = self
                    .service
                    .list_transfers(state, user_id, cursor, i64::from(request.limit))
                    .await?;
                Ok(pb::ListTransfersResponse {
                    transfers: page.transfers.into_iter().map(review_transfer_pb).collect(),
                    next_cursor: page.next_cursor.unwrap_or_default(),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn get_review_transfer_detail(
        &self,
        ctx: Context,
        request: pb::GetReviewTransferDetailRequest,
    ) -> rust_micro::Result<pb::GetReviewTransferDetailResponse> {
        finish(
            scoped(
                &ctx,
                "/transfer.v1.TransferService/GetReviewTransferDetail",
                async {
                    let user = caller(&ctx, &self.verifier)?;
                    require_reviewer(&user)?;
                    let id =
                        Uuid::parse_str(&request.transfer_id).map_err(|_| transfer_not_found())?;
                    let detail = self.service.detail(id).await?;
                    Ok(pb::GetReviewTransferDetailResponse {
                        detail: Some(detail_pb(detail)),
                        result: None,
                    })
                },
            )
            .await,
        )
    }

    async fn list_audit_log(
        &self,
        ctx: Context,
        request: pb::ListAuditLogRequest,
    ) -> rust_micro::Result<pb::ListAuditLogResponse> {
        finish(
            scoped(&ctx, "/transfer.v1.TransferService/ListAuditLog", async {
                let user = caller(&ctx, &self.verifier)?;
                require_admin(&user)?;
                let mut validation = Validation::new();
                let from = match request.from {
                    Some(value) => match datetime_from_pb(Some(value)) {
                        Some(time) => Some(time),
                        None => {
                            validation.add("from", "must be a valid timestamp");
                            None
                        }
                    },
                    None => None,
                };
                let to = match request.to {
                    Some(value) => match datetime_from_pb(Some(value)) {
                        Some(time) => Some(time),
                        None => {
                            validation.add("to", "must be a valid timestamp");
                            None
                        }
                    },
                    None => None,
                };
                if let Some(error) = validation.finish() {
                    return Err(error);
                }
                let cursor = (!request.cursor.trim().is_empty()).then_some(request.cursor.as_str());
                let filter = audit::Filter {
                    query: request.query,
                    action: request.action,
                    from,
                    to,
                };
                let page = self
                    .service
                    .list_audit(filter, cursor, i64::from(request.limit))
                    .await?;
                let entries = page
                    .entries
                    .into_iter()
                    .map(audit_entry_pb)
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(pb::ListAuditLogResponse {
                    entries,
                    next_cursor: page.next_cursor.unwrap_or_default(),
                    result: None,
                })
            })
            .await,
        )
    }
}
