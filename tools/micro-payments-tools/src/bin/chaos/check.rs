use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use uuid::Uuid;

use crate::{
    BoxError,
    load::{Load, Sent},
    status::Checker,
};

/// One of our transfers, as the transfer service has it.
pub struct Record {
    pub id: Uuid,
    pub from: Uuid,
    pub to: Uuid,
    pub key: String,
    pub amount: i64,
    pub state: String,
}

/// The wallet's side of a transfer: the money it set aside.
pub struct Hold {
    pub status: String,
    pub to: Option<Uuid>,
    pub amount: i64,
}

/// One invariant: what it promises, whether it held, and the numbers that say so.
pub struct Verdict {
    pub ok: bool,
    pub promise: String,
    pub detail: String,
}

impl Checker {
    /// Checks, once everything has settled, that the API, the sagas and the
    /// ledger all tell the same story about every cent.
    pub async fn verdicts(&self, load: &Load, deposit: i64) -> Result<Vec<Verdict>, BoxError> {
        let wallets = load.wallets();
        let rows = sqlx::query_as::<_, (Uuid, Uuid, Uuid, String, i64, String)>(
            "SELECT id, from_wallet_id, to_wallet_id, idempotency_key,
                    amount, state::text
             FROM transfers WHERE from_wallet_id = ANY($1)",
        )
        .bind(&wallets)
        .fetch_all(&self.transfer)
        .await
        .map_err(|error| format!("transfers: {error}"))?;
        let records: Vec<Record> = rows
            .into_iter()
            .map(|(id, from, to, key, amount, state)| Record {
                id,
                from,
                to,
                key,
                amount,
                state,
            })
            .collect();
        let ids: Vec<Uuid> = records.iter().map(|record| record.id).collect();

        let mut holds = HashMap::new();
        let rows = sqlx::query_as::<_, (Uuid, String, Option<Uuid>, i64)>(
            "SELECT id, status::text, settled_to, amount FROM holds WHERE id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&self.wallet)
        .await
        .map_err(|error| format!("holds: {error}"))?;
        for (id, status, to, amount) in rows {
            holds.insert(id, Hold { status, to, amount });
        }

        let mut balances = HashMap::new();
        let rows = sqlx::query_as::<_, (Uuid, i64)>(
            "SELECT account_id, balance FROM account_balances WHERE account_id = ANY($1)",
        )
        .bind(&wallets)
        .fetch_all(&self.wallet)
        .await
        .map_err(|error| format!("balances: {error}"))?;
        for (id, balance) in rows {
            balances.insert(id, balance);
        }

        let sent = load
            .sent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|sent| Sent {
                key: sent.key.clone(),
                id: sent.id,
                replayed: sent.replayed,
            })
            .collect::<Vec<_>>();
        Ok(vec![
            requests(&sent, &records),
            sagas(&records),
            ledger(&records, &holds),
            money(load, &records, &balances, deposit),
        ])
    }

    /// Waits for the wallet's reconciliation job to run once more, from the
    /// start, and returns what it found.
    pub async fn reconciled(&self, stopped: &AtomicBool) -> Result<Verdict, BoxError> {
        // It runs every fifteen seconds in Compose: a minute without a run is an error.
        let deadline = Instant::now() + Duration::from_secs(60);
        let since: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT now()")
            .fetch_one(&self.wallet)
            .await
            .map_err(|error| format!("reconciliation: {error}"))?;
        loop {
            let row: Option<(i64, i64)> = sqlx::query_as(
                "SELECT (summary->>'checks')::bigint,
                        jsonb_array_length(summary->'discrepancies')
                 FROM job_runs
                 WHERE job = 'reconcile' AND status = 'succeeded' AND started_at > $1
                 ORDER BY id DESC LIMIT 1",
            )
            .bind(since)
            .fetch_optional(&self.wallet)
            .await
            .map_err(|error| format!("reconciliation: {error}"))?;
            if let Some((checks, found)) = row {
                return Ok(Verdict {
                    ok: found == 0,
                    promise: "the reconciliation finds nothing".to_owned(),
                    detail: format!("{checks} checks · {found} discrepancies"),
                });
            }
            if stopped.load(Ordering::SeqCst) {
                return Err("interrupted".into());
            }
            if Instant::now() >= deadline {
                return Err("reconciliation did not run within a minute".into());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

/// Every request made exactly one transfer, the one the API told us about,
/// however many times we had to send it.
pub fn requests(sent: &[Sent], records: &[Record]) -> Verdict {
    let by_key: HashMap<&str, Uuid> = records
        .iter()
        .map(|record| (record.key.as_str(), record.id))
        .collect();
    let mut answered = 0_usize;
    let mut replayed = 0_usize;
    for item in sent {
        if let Some(id) = item.id
            && by_key.get(item.key.as_str()) == Some(&id)
        {
            answered += 1;
        }
        if item.replayed {
            replayed += 1;
        }
    }
    Verdict {
        ok: answered == sent.len() && records.len() == sent.len(),
        promise: "every request made one transfer".to_owned(),
        detail: format!(
            "{} sent · {} transfers · {replayed} replayed",
            thousands(sent.len() as i64),
            thousands(records.len() as i64)
        ),
    }
}

/// Every saga has ended. Nothing is left half done.
pub fn sagas(records: &[Record]) -> Verdict {
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for record in records {
        *counts.entry(record.state.as_str()).or_default() += 1;
    }
    let completed = counts.get("completed").copied().unwrap_or(0);
    let failed = counts.get("failed").copied().unwrap_or(0);
    let reversed = counts.get("reversed").copied().unwrap_or(0);
    Verdict {
        ok: completed + failed + reversed == records.len() as i64,
        promise: "no transfer stuck".to_owned(),
        detail: format!(
            "{} completed · {failed} failed · {reversed} reversed",
            thousands(completed)
        ),
    }
}

/// The wallet agrees with every saga. A completed transfer's hold was
/// captured, into its receiver's wallet, a reversed one's went back to its
/// sender, and a failed transfer never held anything.
pub fn ledger(records: &[Record], holds: &HashMap<Uuid, Hold>) -> Verdict {
    let mut captured = 0_i64;
    let mut released = 0_i64;
    let mut never = 0_i64;
    let mut wrong = 0_i64;
    for record in records {
        match holds.get(&record.id) {
            None => {
                if record.state != "failed" {
                    wrong += 1;
                } else {
                    never += 1;
                }
            }
            Some(hold) if hold.amount != record.amount => wrong += 1,
            Some(hold)
                if record.state == "completed"
                    && hold.status == "captured"
                    && hold.to == Some(record.to) =>
            {
                captured += 1;
            }
            Some(hold)
                if record.state == "reversed"
                    && hold.status == "released"
                    && hold.to == Some(record.from) =>
            {
                released += 1;
            }
            Some(_) => wrong += 1,
        }
    }
    Verdict {
        ok: wrong == 0,
        promise: "the ledger agrees with every saga".to_owned(),
        detail: format!(
            "{} captured · {released} released · {never} never held · {wrong} wrong",
            thousands(captured)
        ),
    }
}

/// Every wallet holds exactly what its deposit and its completed transfers
/// say, so the total is what we put in.
pub fn money(
    load: &Load,
    records: &[Record],
    balances: &HashMap<Uuid, i64>,
    deposit: i64,
) -> Verdict {
    let mut want: HashMap<Uuid, i64> = HashMap::new();
    for customer in &load.customers {
        want.insert(customer.wallet, deposit);
    }
    for record in records {
        if record.state == "completed" {
            *want.entry(record.from).or_default() -= record.amount;
            *want.entry(record.to).or_default() += record.amount;
        }
    }
    let put_in = deposit * load.customers.len() as i64;
    let mut now = 0_i64;
    let mut off = 0_i64;
    let wallets = load.wallets();
    for wallet in &wallets {
        let balance = balances.get(wallet).copied().unwrap_or(0);
        now += balance;
        if balance != want.get(wallet).copied().unwrap_or(0) {
            off += 1;
        }
    }
    Verdict {
        ok: off == 0 && now == put_in,
        promise: "every balance matches its transfers".to_owned(),
        detail: format!(
            "{} wallets · {off} off · {} in · {} now",
            wallets.len(),
            dollars(put_in),
            dollars(now)
        ),
    }
}

/// Every event left its outbox, and every consumer has it.
pub fn delivered(outbox: i64, consumers: i64, pending: i64) -> Verdict {
    Verdict {
        ok: outbox == 0 && pending == 0,
        promise: "every event delivered".to_owned(),
        detail: format!("{outbox} in outboxes · {consumers} consumers · {pending} pending"),
    }
}

/// Formats `n` like `1,234`.
pub fn thousands(n: i64) -> String {
    let sign = if n < 0 { "-" } else { "" };
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(character);
    }
    format!("{sign}{out}")
}

/// Formats cents like `$1,234.56`.
pub fn dollars(cents: i64) -> String {
    format!("${}.{:02}", thousands(cents / 100), (cents % 100).abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Client, Customer};
    use std::sync::{Arc, Mutex};

    #[test]
    fn formatting_matches_go() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1234), "1,234");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(dollars(123456), "$1,234.56");
        assert_eq!(dollars(5), "$0.05");
    }

    #[test]
    fn requests_and_sagas_verdicts() {
        let id = Uuid::new_v4();
        let sent = vec![
            Sent {
                key: "a".to_owned(),
                id: Some(id),
                replayed: true,
            },
            Sent {
                key: "b".to_owned(),
                id: None,
                replayed: false,
            },
        ];
        let records = vec![Record {
            id,
            from: Uuid::new_v4(),
            to: Uuid::new_v4(),
            key: "a".to_owned(),
            amount: 100,
            state: "completed".to_owned(),
        }];
        let verdict = requests(&sent, &records);
        assert!(!verdict.ok);
        assert!(verdict.detail.contains("2 sent"));
        assert!(verdict.detail.contains("1 replayed"));
        let verdict = sagas(&records);
        assert!(verdict.ok);
        assert!(verdict.detail.contains("1 completed"));
    }

    #[test]
    fn ledger_and_money_verdicts() {
        let from = Uuid::new_v4();
        let to = Uuid::new_v4();
        let id = Uuid::new_v4();
        let records = vec![Record {
            id,
            from,
            to,
            key: "k".to_owned(),
            amount: 500,
            state: "completed".to_owned(),
        }];
        let holds = HashMap::from([(
            id,
            Hold {
                status: "captured".to_owned(),
                to: Some(to),
                amount: 500,
            },
        )]);
        assert!(ledger(&records, &holds).ok);
        let wrong = HashMap::from([(
            id,
            Hold {
                status: "released".to_owned(),
                to: Some(from),
                amount: 500,
            },
        )]);
        assert!(!ledger(&records, &wrong).ok);

        let client = Arc::new(Client::new("http://127.0.0.1:1").unwrap());
        let load = Load {
            client,
            customers: vec![
                Customer {
                    token: String::new(),
                    wallet: from,
                },
                Customer {
                    token: String::new(),
                    wallet: to,
                },
            ],
            elsewhere: Customer {
                token: String::new(),
                wallet: Uuid::new_v4(),
            },
            sent: Mutex::new(Vec::new()),
            started: std::sync::atomic::AtomicI64::new(0),
        };
        let balances = HashMap::from([(from, 4500), (to, 5500)]);
        let verdict = money(&load, &records, &balances, 5000);
        assert!(verdict.ok, "{}", verdict.detail);
        assert!(delivered(0, 2, 0).ok);
        assert!(!delivered(1, 2, 0).ok);
    }
}
