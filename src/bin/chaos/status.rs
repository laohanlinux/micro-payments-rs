use std::collections::HashMap;

use async_nats::jetstream;
use futures_util::TryStreamExt as _;
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

use crate::BoxError;

/// Looks at the system from the inside: the wallet's and the transfer
/// service's databases, and NATS.
pub struct Checker {
    pub wallet: PgPool,
    pub transfer: PgPool,
    pub jetstream: jetstream::Context,
}

/// Where things stand right now: our transfers, by state, and the events
/// still waiting in an outbox.
#[derive(Default)]
pub struct Status {
    pub states: HashMap<String, i64>,
    pub outbox: i64,
}

impl Status {
    /// How many of our transfers are still in their saga.
    pub fn in_flight(&self) -> i64 {
        ["pending", "in_review", "funds_held", "compensating"]
            .iter()
            .map(|state| self.states.get(*state).copied().unwrap_or(0))
            .sum()
    }
}

impl Checker {
    pub async fn connect(
        wallet_url: &str,
        transfer_url: &str,
        nats_url: &str,
    ) -> Result<Self, BoxError> {
        let wallet = PgPoolOptions::new()
            .max_connections(4)
            .connect(wallet_url)
            .await?;
        let transfer = PgPoolOptions::new()
            .max_connections(4)
            .connect(transfer_url)
            .await?;
        let client = micro_payments_rs::platform::nats::connect(nats_url, "chaos").await?;
        let jetstream = jetstream::new(client);
        Ok(Self {
            wallet,
            transfer,
            jetstream,
        })
    }

    /// Asks both databases where our transfers are, and what's left in their
    /// outboxes.
    pub async fn status(&self, wallets: &[Uuid]) -> Result<Status, BoxError> {
        let mut status = Status::default();
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT state::text, count(*) FROM transfers
             WHERE from_wallet_id = ANY($1) GROUP BY state",
        )
        .bind(wallets)
        .fetch_all(&self.transfer)
        .await
        .map_err(|error| format!("transfers: {error}"))?;
        for (state, count) in rows {
            status.states.insert(state, count);
        }
        for pool in [&self.wallet, &self.transfer] {
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM outbox WHERE published_at IS NULL")
                    .fetch_one(pool)
                    .await
                    .map_err(|error| format!("outbox: {error}"))?;
            status.outbox += count;
        }
        Ok(status)
    }

    /// Counts the consumers on every stream, and the messages they haven't
    /// acknowledged yet.
    pub async fn backlog(&self) -> Result<(i64, i64), BoxError> {
        let mut consumers = 0_i64;
        let mut pending = 0_i64;
        let mut names = self.jetstream.stream_names();
        while let Some(name) = names.try_next().await? {
            let stream = self
                .jetstream
                .get_stream(&name)
                .await
                .map_err(|error| format!("stream {name}: {error}"))?;
            let mut infos = stream.consumers();
            while let Some(info) = infos
                .try_next()
                .await
                .map_err(|error| format!("consumers of {name}: {error}"))?
            {
                consumers += 1;
                pending += info.num_pending as i64 + info.num_ack_pending as i64;
            }
        }
        Ok((consumers, pending))
    }
}
