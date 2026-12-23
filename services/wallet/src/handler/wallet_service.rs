//! `wallet.v1.WalletService` gRPC handler: maps each RPC method to the domain.

use std::sync::Arc;

use chrono::{DateTime, Months, NaiveDate, TimeZone as _, Utc};
use prost::Message as _;
use rust_micro::Context;
use uuid::Uuid;

use payments_shared::{
    platform::{
        authn::Verifier,
        errors::{AppError, Validation},
        idempotency::{self, Key, Store as KeyStore},
    },
    proto::generated::services::{WalletServiceService, register_wallet_service},
};

use super::common::{
    caller, decode_response, finish, from_money, money_pb, parse_id, pb, replayed, scoped,
    timestamp,
};
use crate::domain::{
    model::{Account, Conversion, Entry, EntryPage, FxQuote, Money, StatementLine},
    service::{DEFAULT_PAGE_SIZE, QuoteRequest as ServiceQuoteRequest, Service},
};

pub use payments_shared::proto::generated::services::WalletServiceClient;

#[derive(Clone)]
pub struct WalletServiceHandler {
    service: Service,
    keys: Arc<KeyStore>,
    verifier: Arc<Verifier>,
}

/// Registers `WalletService` on a rust-micro server.
pub fn register(
    server: &rust_micro::server::Server,
    service: Service,
    keys: KeyStore,
    verifier: Verifier,
) -> rust_micro::Result<()> {
    register_wallet_service(
        server,
        Arc::new(WalletServiceHandler {
            service,
            keys: Arc::new(keys),
            verifier: Arc::new(verifier),
        }),
    )
}

fn request_key(
    scope: Uuid,
    value: &str,
    method: &str,
    request: &impl prost::Message,
) -> Result<Key, AppError> {
    if value.is_empty() || value.len() > 255 {
        let mut validation = Validation::new();
        validation.add("idempotency_key", "must be 1 to 255 characters");
        return Err(validation.finish().expect("a recorded field"));
    }
    let body = request.encode_to_vec();
    Ok(Key::new(
        scope.to_string(),
        value,
        idempotency::fingerprint_bytes("gRPC", method, &body),
    ))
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

fn entry_pb(entry: &Entry) -> pb::Entry {
    pb::Entry {
        id: entry.id,
        transaction_id: entry.transaction_id.to_string(),
        direction: entry.direction.as_str().to_owned(),
        amount: Some(money_pb(&Money {
            amount: entry.amount,
            currency: entry.currency.clone(),
        })),
        create_time: Some(timestamp(entry.created_at)),
    }
}

fn statement_line_pb(line: &StatementLine) -> pb::StatementLine {
    pb::StatementLine {
        posted_at: Some(timestamp(line.posted_at)),
        transaction_id: line.transaction_id.to_string(),
        description: line.description.clone(),
        amount_minor: line.amount,
        balance_minor: line.balance,
        currency: line.currency.clone(),
    }
}

fn quote_pb(quote: &FxQuote) -> pb::Quote {
    pb::Quote {
        id: quote.id.to_string(),
        sell: Some(pb::Money {
            amount_minor: quote.sell_amount,
            currency: quote.sell_currency.clone(),
        }),
        buy: Some(pb::Money {
            amount_minor: quote.buy_amount,
            currency: quote.buy_currency.clone(),
        }),
        fee: Some(pb::Money {
            amount_minor: quote.fee,
            currency: quote.sell_currency.clone(),
        }),
        rate: quote.rate.to_string(),
        expires_at: Some(timestamp(quote.expires_at)),
        transaction_id: quote
            .transaction_id
            .map(|id| id.to_string())
            .unwrap_or_default(),
    }
}

fn entries_pb(page: EntryPage) -> pb::ListEntriesResponse {
    pb::ListEntriesResponse {
        entries: page.entries.iter().map(entry_pb).collect(),
        next_cursor: page.next_cursor,
        result: None,
    }
}

fn conversion_pb(conversion: &Conversion) -> pb::Conversion {
    pb::Conversion {
        transaction_id: conversion.transaction_id.to_string(),
        quote_id: conversion.quote_id.to_string(),
        sell: Some(pb::Money {
            amount_minor: conversion.sell_amount,
            currency: conversion.sell_currency.clone(),
        }),
        buy: Some(pb::Money {
            amount_minor: conversion.buy_amount,
            currency: conversion.buy_currency.clone(),
        }),
        fee: Some(pb::Money {
            amount_minor: conversion.fee,
            currency: conversion.sell_currency.clone(),
        }),
        rate: conversion.rate.to_string(),
        status: "completed".to_owned(),
        create_time: Some(timestamp(conversion.created_at)),
    }
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

fn midnight(date: NaiveDate) -> DateTime<Utc> {
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight is a valid time"))
}

fn period(from: &str, to: &str) -> Result<(NaiveDate, NaiveDate), AppError> {
    let mut validation = Validation::new();
    let from_date = parse_date(from).or_else(|| {
        validation.add("from", "must be a date, like 2026-11-30");
        None
    });
    let to_date = parse_date(to).or_else(|| {
        validation.add("to", "must be a date, like 2026-11-30");
        None
    });
    let (Some(from_date), Some(to_date)) = (from_date, to_date) else {
        return Err(validation.finish().expect("a recorded field"));
    };
    let limit = from_date.checked_add_months(Months::new(12));
    if to_date < from_date || limit.is_none_or(|limit| to_date > limit) {
        validation.add("to", "must be on or after from, and at most a year later");
        return Err(validation.finish().expect("a recorded field"));
    }
    Ok((from_date, to_date))
}

#[rust_micro::async_trait]
impl WalletServiceService for WalletServiceHandler {
    async fn create_wallet(
        &self,
        ctx: Context,
        request: pb::CreateWalletRequest,
    ) -> rust_micro::Result<pb::CreateWalletResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.WalletService/CreateWallet", async {
                let caller = caller(&ctx, &self.verifier)?;
                let account = self
                    .service
                    .create_wallet(&caller.to_string(), &request.currency)
                    .await?;
                Ok(pb::CreateWalletResponse {
                    wallet: Some(wallet_pb(account)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn get_wallet(
        &self,
        ctx: Context,
        request: pb::GetWalletRequest,
    ) -> rust_micro::Result<pb::GetWalletResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.WalletService/GetWallet", async {
                let caller = caller(&ctx, &self.verifier)?;
                let id = parse_id("wallet_id", &request.wallet_id)?;
                let account = self.service.as_user(caller).wallet(id).await?;
                Ok(pb::GetWalletResponse {
                    wallet: Some(wallet_pb(account)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn get_balance(
        &self,
        ctx: Context,
        request: pb::GetBalanceRequest,
    ) -> rust_micro::Result<pb::GetBalanceResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.WalletService/GetBalance", async {
                let caller = caller(&ctx, &self.verifier)?;
                let id = parse_id("wallet_id", &request.wallet_id)?;
                let balance = self.service.as_user(caller).balance(id).await?;
                Ok(pb::GetBalanceResponse {
                    wallet_id: balance.account_id.to_string(),
                    balance: Some(money_pb(&Money {
                        amount: balance.balance,
                        currency: balance.currency,
                    })),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn deposit(
        &self,
        ctx: Context,
        request: pb::DepositRequest,
    ) -> rust_micro::Result<pb::DepositResponse> {
        finish(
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
                let service = self.service.as_user(scope);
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
                            result: None,
                        };
                        Ok(idempotency::Response {
                            status: 0,
                            body: response.encode_to_vec(),
                            replayed: false,
                        })
                    })
                    .await?;
                replayed(&ctx, stored.replayed);
                decode_response(&stored.body)
            })
            .await,
        )
    }

    async fn transfer(
        &self,
        ctx: Context,
        request: pb::TransferRequest,
    ) -> rust_micro::Result<pb::TransferResponse> {
        finish(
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
                let service = self.service.as_user(scope);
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
                            result: None,
                        };
                        Ok(idempotency::Response {
                            status: 0,
                            body: response.encode_to_vec(),
                            replayed: false,
                        })
                    })
                    .await?;
                replayed(&ctx, stored.replayed);
                decode_response(&stored.body)
            })
            .await,
        )
    }

    async fn list_entries(
        &self,
        ctx: Context,
        request: pb::ListEntriesRequest,
    ) -> rust_micro::Result<pb::ListEntriesResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.WalletService/ListEntries", async {
                let caller = caller(&ctx, &self.verifier)?;
                let id = parse_id("wallet_id", &request.wallet_id)?;
                let limit = if request.limit == 0 {
                    DEFAULT_PAGE_SIZE
                } else {
                    request.limit
                };
                let page = self
                    .service
                    .as_user(caller)
                    .entries(id, &request.cursor, limit)
                    .await?;
                Ok(entries_pb(page))
            })
            .await,
        )
    }

    async fn get_statement(
        &self,
        ctx: Context,
        request: pb::GetStatementRequest,
    ) -> rust_micro::Result<pb::GetStatementResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.WalletService/GetStatement", async {
                let caller = caller(&ctx, &self.verifier)?;
                let id = parse_id("wallet_id", &request.wallet_id)?;
                let (from, to) = period(&request.from, &request.to)?;
                let lines = self
                    .service
                    .as_user(caller)
                    .statement(id, midnight(from), midnight(to))
                    .await?;
                Ok(pb::GetStatementResponse {
                    lines: lines.iter().map(statement_line_pb).collect(),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn quote(
        &self,
        ctx: Context,
        request: pb::QuoteRequest,
    ) -> rust_micro::Result<pb::QuoteResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.WalletService/Quote", async {
                let caller = caller(&ctx, &self.verifier)?;
                let quote = self
                    .service
                    .quote(
                        caller,
                        ServiceQuoteRequest {
                            from: request.from_currency,
                            to: request.to_currency,
                            sell_amount: request.sell_amount_minor,
                            buy_amount: request.buy_amount_minor,
                        },
                    )
                    .await?;
                Ok(pb::QuoteResponse {
                    quote: Some(quote_pb(&quote)),
                    result: None,
                })
            })
            .await,
        )
    }

    async fn convert(
        &self,
        ctx: Context,
        request: pb::ConvertRequest,
    ) -> rust_micro::Result<pb::ConvertResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.WalletService/Convert", async {
                let scope = caller(&ctx, &self.verifier)?;
                let id = parse_id("quote_id", &request.quote_id)?;
                let key = request_key(
                    scope,
                    &request.idempotency_key,
                    "/wallet.v1.WalletService/Convert",
                    &request,
                )?;
                let service = self.service.clone();
                let stored = self
                    .keys
                    .run(&key, async move |transaction| {
                        let used = service.convert_in(&mut *transaction, scope, id).await?;
                        let response = pb::ConvertResponse {
                            quote: Some(quote_pb(&used)),
                            result: None,
                        };
                        Ok(idempotency::Response {
                            status: 0,
                            body: response.encode_to_vec(),
                            replayed: false,
                        })
                    })
                    .await?;
                replayed(&ctx, stored.replayed);
                decode_response(&stored.body)
            })
            .await,
        )
    }

    async fn list_conversions(
        &self,
        ctx: Context,
        request: pb::ListConversionsRequest,
    ) -> rust_micro::Result<pb::ListConversionsResponse> {
        finish(
            scoped(&ctx, "/wallet.v1.WalletService/ListConversions", async {
                let caller = caller(&ctx, &self.verifier)?;
                let limit = if request.limit == 0 {
                    DEFAULT_PAGE_SIZE
                } else {
                    request.limit
                };
                let page = self
                    .service
                    .conversions(caller, &request.cursor, limit)
                    .await?;
                Ok(pb::ListConversionsResponse {
                    conversions: page.conversions.iter().map(conversion_pb).collect(),
                    next_cursor: page.next_cursor,
                    result: None,
                })
            })
            .await,
        )
    }
}
