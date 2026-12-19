use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};

use rand::Rng as _;
use serde_json::{Value, json};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::client::{Client, Customer, Request};

/// A sent transfer: the key we sent it with, and what the API said.
pub struct Sent {
    pub key: String,
    /// The transfer's ID, or `None`: we never got an answer.
    pub id: Option<Uuid>,
    /// A retry found it already there.
    pub replayed: bool,
}

/// A load sends transfers between customers at a steady rate, like clients do,
/// whatever happens to the system meanwhile, and keeps track of each one.
pub struct Load {
    pub client: Arc<Client>,
    pub customers: Vec<Customer>,
    pub elsewhere: Customer,
    pub sent: Mutex<Vec<Sent>>,
    pub started: AtomicI64,
}

impl Load {
    /// Sends `rate` transfers a second for `duration`, then waits for every
    /// one of them to get a final answer, or to give up.
    pub async fn run(self: Arc<Self>, stopped: Arc<AtomicBool>, rate: i64, duration: Duration) {
        let interval = Duration::from_secs_f64(1.0 / rate.max(1) as f64);
        let mut ticker = tokio::time::interval(interval);
        let deadline = tokio::time::Instant::now() + duration;
        let mut tasks = JoinSet::new();
        loop {
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            tokio::select! {
                _ = ticker.tick() => {
                    let this = self.clone();
                    let stop = stopped.clone();
                    tasks.spawn(async move {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(120),
                            this.transfer(stop),
                        ).await;
                    });
                }
                _ = tokio::time::sleep_until(deadline) => break,
            }
        }
        while tasks.join_next().await.is_some() {}
    }

    /// Sends between one and five dollars from a customer to another, or,
    /// once in fifty, to the wallet in another currency.
    async fn transfer(&self, stopped: Arc<AtomicBool>) {
        self.started.fetch_add(1, Ordering::SeqCst);
        let n = self.customers.len();
        let i = rand::rng().random_range(0..n);
        let from = &self.customers[i];
        let mut to = self.customers[(i + 1 + rand::rng().random_range(0..n - 1)) % n].wallet;
        if rand::rng().random_range(0..50) == 0 {
            to = self.elsewhere.wallet;
        }
        let amount = 100 + rand::rng().random_range(0..401);
        let key = Uuid::new_v4().to_string();
        let request = Request {
            path: "/v1/transfers".to_owned(),
            token: from.token.clone(),
            key: key.clone(),
            body: json!({
                "from": from.wallet,
                "to": to,
                "amount": amount,
                "currency": "USD",
            }),
        };
        let mut out = Value::Null;
        let replayed = self
            .client
            .send(&stopped, &request, Some(&mut out))
            .await
            .unwrap_or(false);
        let id = out["id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok());
        self.sent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Sent { key, id, replayed });
    }

    /// The IDs of every wallet in the load.
    pub fn wallets(&self) -> Vec<Uuid> {
        let mut ids = vec![self.elsewhere.wallet];
        ids.extend(self.customers.iter().map(|customer| customer.wallet));
        ids
    }
}
