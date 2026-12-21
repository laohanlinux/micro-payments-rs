//! `wallet.v1.HoldService` gRPC handler: maps each RPC method to the domain.

use std::sync::Arc;

use payments_shared::proto::generated::services::{HoldServiceService, register_hold_service};
use rust_micro::Context;

use super::common::{finish, from_money, parse_id, pb, scoped};
use crate::domain::{model::Hold, service::Service};

pub use payments_shared::proto::generated::services::HoldServiceClient;

#[derive(Clone)]
pub struct HoldServiceHandler {
    service: Service,
}

/// Registers `HoldService` on a rust-micro server.
pub fn register(server: &rust_micro::server::Server, service: Service) -> rust_micro::Result<()> {
    register_hold_service(server, Arc::new(HoldServiceHandler { service }))
}

fn hold_pb(hold: Hold) -> pb::Hold {
    pb::Hold {
        id: hold.id.to_string(),
        wallet_id: hold.wallet_id.to_string(),
        amount: Some(pb::Money {
            amount_minor: hold.amount,
            currency: hold.currency.clone(),
        }),
        status: hold.status.as_str().to_owned(),
    }
}

#[rust_micro::async_trait]
impl HoldServiceService for HoldServiceHandler {
    async fn hold(
        &self,
        ctx: Context,
        request: pb::HoldRequest,
    ) -> rust_micro::Result<pb::HoldResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.HoldService/Hold", async {
                let id = parse_id("hold_id", &request.hold_id)?;
                let owner = parse_id("owner_id", &request.owner_id)?;
                let wallet = parse_id("wallet_id", &request.wallet_id)?;
                let hold = self
                    .service
                    .as_user(owner)
                    .hold(id, wallet, from_money(request.amount.as_ref()))
                    .await?;
                Ok(pb::HoldResponse {
                    hold: Some(hold_pb(hold)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn capture(
        &self,
        ctx: Context,
        request: pb::CaptureRequest,
    ) -> rust_micro::Result<pb::CaptureResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.HoldService/Capture", async {
                let id = parse_id("hold_id", &request.hold_id)?;
                let to = parse_id("to_wallet_id", &request.to_wallet_id)?;
                let hold = self.service.capture(id, to).await?;
                Ok(pb::CaptureResponse {
                    hold: Some(hold_pb(hold)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn release(
        &self,
        ctx: Context,
        request: pb::ReleaseRequest,
    ) -> rust_micro::Result<pb::ReleaseResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.HoldService/Release", async {
                let id = parse_id("hold_id", &request.hold_id)?;
                let hold = self.service.release(id).await?;
                Ok(pb::ReleaseResponse {
                    hold: Some(hold_pb(hold)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn describe_wallet(
        &self,
        ctx: Context,
        request: pb::DescribeWalletRequest,
    ) -> rust_micro::Result<pb::DescribeWalletResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.HoldService/DescribeWallet", async {
                let id = parse_id("wallet_id", &request.wallet_id)?;
                let account = self.service.wallet(id).await?;
                Ok(pb::DescribeWalletResponse {
                    wallet: Some(wallet_pb(account)),
                    result: None,
                })
            })
            .await,
        )
    }
}

fn wallet_pb(account: crate::domain::model::Account) -> pb::Wallet {
    pb::Wallet {
        id: account.id.to_string(),
        owner_id: account
            .owner_id
            .map(|id| id.to_string())
            .unwrap_or_default(),
        currency: account.currency,
        create_time: Some(super::common::timestamp(account.created_at)),
        frozen: account.frozen,
    }
}
