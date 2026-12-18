//! The wallet API over rust-micro RPC, with protobuf payloads generated from
//! `proto/wallet/v1/wallet.proto`.

use std::{future::Future, sync::Arc};

use prost::Message as _;
use prost_types::Timestamp;
use rust_micro::Context;
use tracing::Instrument as _;
use uuid::Uuid;

use crate::{
    platform::{
        authn::{self, Verifier},
        errors::{AppError, Validation},
        http::{generate_request_id, valid_request_id},
        idempotency::{self, Key, Store as KeyStore},
        request_context::{self, RequestContext},
        telemetry::{self, SpanContext, SpanKind, SpanStatus},
    },
    wallet::{
        model::{Account, Hold, HoldStatus, Money},
        service::Service,
    },
};

#[allow(dead_code, unused_imports, clippy::all)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/rust_micro.rs"));
}

pub use generated::services::{HoldServiceClient, WalletServiceClient};

pub mod pb {
    pub use super::generated::wallet::v1::*;
}

use generated::services::{
    HoldServiceService, WalletServiceService, register_hold_service, register_wallet_service,
};

#[derive(Clone)]
pub struct WalletGrpc {
    service: Service,
    keys: Arc<KeyStore>,
    verifier: Arc<Verifier>,
}

#[derive(Clone)]
pub struct HoldGrpc {
    service: Service,
}

/// Registers `WalletService` and `HoldService` on a rust-micro server.
pub fn register(
    server: &rust_micro::server::Server,
    service: Service,
    keys: KeyStore,
    verifier: Verifier,
) -> rust_micro::Result<()> {
    register_wallet_service(
        server,
        Arc::new(WalletGrpc {
            service: service.clone(),
            keys: Arc::new(keys),
            verifier: Arc::new(verifier),
        }),
    )?;
    register_hold_service(server, Arc::new(HoldGrpc { service }))?;
    Ok(())
}

fn micro(error: AppError) -> rust_micro::Error {
    error.to_micro_error("wallet")
}

fn caller(ctx: &Context, verifier: &Verifier) -> Result<Uuid, rust_micro::Error> {
    let value = ctx.value("authorization").unwrap_or("");
    let token = authn::bearer(value);
    if token.is_empty() {
        return Err(micro(authn::missing_token()));
    }
    verifier.verify(token).map(|user| user.id).map_err(micro)
}

fn parse_id(field: &str, value: &str) -> Result<Uuid, rust_micro::Error> {
    Uuid::parse_str(value).map_err(|_| {
        let mut validation = Validation::new();
        validation.add(field, "must be a UUID");
        micro(validation.finish().expect("a recorded field"))
    })
}

fn request_key(
    scope: Uuid,
    value: &str,
    method: &str,
    request: &impl prost::Message,
) -> Result<Key, rust_micro::Error> {
    if value.is_empty() || value.len() > 255 {
        let mut validation = Validation::new();
        validation.add("idempotency_key", "must be 1 to 255 characters");
        return Err(micro(validation.finish().expect("a recorded field")));
    }
    let body = request.encode_to_vec();
    Ok(Key::new(
        scope.to_string(),
        value,
        idempotency::fingerprint_bytes("gRPC", method, &body),
    ))
}

fn timestamp(value: chrono::DateTime<chrono::Utc>) -> Timestamp {
    Timestamp {
        seconds: value.timestamp(),
        nanos: value.timestamp_subsec_nanos() as i32,
    }
}

fn money_pb(money: &Money) -> pb::Money {
    pb::Money {
        amount_minor: money.amount,
        currency: money.currency.clone(),
    }
}

fn from_money(money: Option<&pb::Money>) -> Money {
    match money {
        Some(money) => Money {
            amount: money.amount_minor,
            currency: money.currency.clone(),
        },
        None => Money {
            amount: 0,
            currency: String::new(),
        },
    }
}

fn wallet_pb(account: Account) -> pb::Wallet {
    pb::Wallet {
        id: account.id.to_string(),
        owner_id: account
            .owner_id
            .map(|id| id.to_string())
            .unwrap_or_default(),
        currency: account.currency,
        create_time: Some(timestamp(account.created_at)),
        frozen: account.frozen,
    }
}

fn hold_pb(hold: Hold) -> pb::Hold {
    pb::Hold {
        id: hold.id.to_string(),
        wallet_id: hold.wallet_id.to_string(),
        amount: Some(money_pb(&Money {
            amount: hold.amount,
            currency: hold.currency.clone(),
        })),
        status: match hold.status {
            HoldStatus::Held => "held",
            HoldStatus::Captured => "captured",
            HoldStatus::Released => "released",
        }
        .to_owned(),
    }
}

fn decode_response<T: prost::Message + Default>(body: &[u8]) -> Result<T, rust_micro::Error> {
    T::decode(body)
        .map_err(|error| rust_micro::Error::internal_server_error("wallet", error.to_string()))
}

fn context_from(ctx: &Context) -> RequestContext {
    let sent = ctx.value("x-request-id").unwrap_or("");
    let request_id = if valid_request_id(sent) {
        sent.to_owned()
    } else if !ctx.id().is_empty() {
        ctx.id().to_owned()
    } else {
        generate_request_id()
    };
    let parent = ctx
        .value("traceparent")
        .and_then(SpanContext::parse)
        .or_else(|| {
            let trace_id = ctx.value("Micro-Trace-Id")?;
            let span_id = ctx.value("Micro-Span-Id")?;
            SpanContext::parse(&format!("00-{trace_id}-{span_id}-01"))
        });
    let peer = ctx.value("peer").unwrap_or("").to_owned();
    request_context::from_trace(parent, request_id, peer)
}

async fn scoped<T, F>(ctx: &Context, method: &str, future: F) -> rust_micro::Result<T>
where
    F: Future<Output = rust_micro::Result<T>>,
{
    let context = context_from(ctx);
    ctx.set_response_value("x-request-id", context.request_id.clone());
    let trace = context
        .trace
        .clone()
        .unwrap_or_else(|| SpanContext::new(telemetry::should_sample()));
    let mut telemetry_span =
        telemetry::Span::start(method, SpanKind::Server, &trace, context.parent_span_id)
            .attribute("rpc.system", "grpc")
            .attribute("rpc.method", method.to_owned());
    if !context.peer.is_empty() {
        telemetry_span.set_attribute("peer.service", context.peer.clone());
    }
    let trace_id = trace.trace_id_hex();
    let span = tracing::info_span!(
        "rpc",
        request_id = %context.request_id,
        trace_id = %trace_id
    );
    let result = request_context::scope(context, future.instrument(span)).await;
    match &result {
        Ok(_) => telemetry_span.set_status(SpanStatus::Ok),
        Err(error) => {
            telemetry_span.set_attribute("rpc.grpc.status_code", error.code.to_string());
            telemetry_span.set_status(SpanStatus::Error(error.detail.clone()));
        }
    }
    telemetry_span.finish();
    result
}

#[rust_micro::async_trait]
impl WalletServiceService for WalletGrpc {
    async fn create_wallet(
        &self,
        ctx: Context,
        request: pb::CreateWalletRequest,
    ) -> rust_micro::Result<pb::CreateWalletResponse> {
        scoped(&ctx, "/wallet.v1.WalletService/CreateWallet", async {
            let caller = caller(&ctx, &self.verifier)?;
            let account = self
                .service
                .create_wallet(&caller.to_string(), &request.currency)
                .await
                .map_err(micro)?;
            Ok(pb::CreateWalletResponse {
                wallet: Some(wallet_pb(account)),
            })
        })
        .await
    }

    async fn get_wallet(
        &self,
        ctx: Context,
        request: pb::GetWalletRequest,
    ) -> rust_micro::Result<pb::GetWalletResponse> {
        scoped(&ctx, "/wallet.v1.WalletService/GetWallet", async {
            let caller = caller(&ctx, &self.verifier)?;
            let id = parse_id("wallet_id", &request.wallet_id)?;
            let account = self
                .service
                .as_user(caller)
                .wallet(id)
                .await
                .map_err(micro)?;
            Ok(pb::GetWalletResponse {
                wallet: Some(wallet_pb(account)),
            })
        })
        .await
    }

    async fn get_balance(
        &self,
        ctx: Context,
        request: pb::GetBalanceRequest,
    ) -> rust_micro::Result<pb::GetBalanceResponse> {
        scoped(&ctx, "/wallet.v1.WalletService/GetBalance", async {
            let caller = caller(&ctx, &self.verifier)?;
            let id = parse_id("wallet_id", &request.wallet_id)?;
            let balance = self
                .service
                .as_user(caller)
                .balance(id)
                .await
                .map_err(micro)?;
            Ok(pb::GetBalanceResponse {
                wallet_id: balance.account_id.to_string(),
                balance: Some(money_pb(&Money {
                    amount: balance.balance,
                    currency: balance.currency,
                })),
            })
        })
        .await
    }

    async fn deposit(
        &self,
        ctx: Context,
        request: pb::DepositRequest,
    ) -> rust_micro::Result<pb::DepositResponse> {
        scoped(&ctx, "/wallet.v1.WalletService/Deposit", async {
            let scope = caller(&ctx, &self.verifier)?;
            let id = parse_id("wallet_id", &request.wallet_id)?;
            let key = request_key(
                scope,
                &request.idempotency_key,
                "/wallet.v1.WalletService/Deposit",
                &request,
            )?;
            let amount = from_money(request.amount.as_ref());
            let service = self.service.clone();
            let stored = self
                .keys
                .run(&key, async move |transaction| {
                    let posted = service
                        .deposit_in(&mut *transaction, id, amount.clone())
                        .await?;
                    let response = pb::DepositResponse {
                        transaction_id: posted.transaction.id.to_string(),
                        wallet_id: id.to_string(),
                        amount: Some(money_pb(&amount)),
                        create_time: Some(timestamp(posted.transaction.created_at)),
                    };
                    Ok(idempotency::Response {
                        status: 0,
                        body: response.encode_to_vec(),
                        replayed: false,
                    })
                })
                .await
                .map_err(micro)?;
            decode_response(&stored.body)
        })
        .await
    }

    async fn transfer(
        &self,
        ctx: Context,
        request: pb::TransferRequest,
    ) -> rust_micro::Result<pb::TransferResponse> {
        scoped(&ctx, "/wallet.v1.WalletService/Transfer", async {
            let scope = caller(&ctx, &self.verifier)?;
            let key = request_key(
                scope,
                &request.idempotency_key,
                "/wallet.v1.WalletService/Transfer",
                &request,
            )?;
            let amount = from_money(request.amount.as_ref());
            let from = request.from_wallet_id.clone();
            let to = request.to_wallet_id.clone();
            let service = self.service.clone();
            let stored = self
                .keys
                .run(&key, async move |transaction| {
                    let transfer = service
                        .transfer_in(&mut *transaction, &from, &to, amount.clone())
                        .await?;
                    let response = pb::TransferResponse {
                        transaction_id: transfer.transaction_id.to_string(),
                        from_wallet_id: transfer.from.to_string(),
                        to_wallet_id: transfer.to.to_string(),
                        amount: Some(money_pb(&transfer.amount)),
                        create_time: Some(timestamp(transfer.created_at)),
                    };
                    Ok(idempotency::Response {
                        status: 0,
                        body: response.encode_to_vec(),
                        replayed: false,
                    })
                })
                .await
                .map_err(micro)?;
            decode_response(&stored.body)
        })
        .await
    }
}

#[rust_micro::async_trait]
impl HoldServiceService for HoldGrpc {
    async fn hold(
        &self,
        ctx: Context,
        request: pb::HoldRequest,
    ) -> rust_micro::Result<pb::HoldResponse> {
        scoped(&ctx, "/wallet.v1.HoldService/Hold", async {
            let id = parse_id("hold_id", &request.hold_id)?;
            let owner = parse_id("owner_id", &request.owner_id)?;
            let wallet = parse_id("wallet_id", &request.wallet_id)?;
            let hold = self
                .service
                .as_user(owner)
                .hold(id, wallet, from_money(request.amount.as_ref()))
                .await
                .map_err(micro)?;
            Ok(pb::HoldResponse {
                hold: Some(hold_pb(hold)),
            })
        })
        .await
    }

    async fn capture(
        &self,
        ctx: Context,
        request: pb::CaptureRequest,
    ) -> rust_micro::Result<pb::CaptureResponse> {
        scoped(&ctx, "/wallet.v1.HoldService/Capture", async {
            let id = parse_id("hold_id", &request.hold_id)?;
            let to = parse_id("to_wallet_id", &request.to_wallet_id)?;
            let hold = self.service.capture(id, to).await.map_err(micro)?;
            Ok(pb::CaptureResponse {
                hold: Some(hold_pb(hold)),
            })
        })
        .await
    }

    async fn release(
        &self,
        ctx: Context,
        request: pb::ReleaseRequest,
    ) -> rust_micro::Result<pb::ReleaseResponse> {
        scoped(&ctx, "/wallet.v1.HoldService/Release", async {
            let id = parse_id("hold_id", &request.hold_id)?;
            let hold = self.service.release(id).await.map_err(micro)?;
            Ok(pb::ReleaseResponse {
                hold: Some(hold_pb(hold)),
            })
        })
        .await
    }

    async fn describe_wallet(
        &self,
        ctx: Context,
        request: pb::DescribeWalletRequest,
    ) -> rust_micro::Result<pb::DescribeWalletResponse> {
        scoped(&ctx, "/wallet.v1.HoldService/DescribeWallet", async {
            let id = parse_id("wallet_id", &request.wallet_id)?;
            let account = self.service.wallet(id).await.map_err(micro)?;
            Ok(pb::DescribeWalletResponse {
                wallet: Some(wallet_pb(account)),
            })
        })
        .await
    }
}
