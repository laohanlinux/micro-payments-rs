//! Command chaos is a game day in a box. It sends a steady stream of
//! transfers through the gateway, the way a careful client does, while things
//! break. Then it waits for the system to settle, and checks, against the
//! ledger itself, that no money was lost, made up, or moved twice.

mod check;
mod client;
mod load;
mod status;

use std::{
    collections::HashMap,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use micro_payments_rs::platform::config::parse_duration;
use tokio::{
    io::{AsyncBufReadExt as _, BufReader},
    task::JoinSet,
};

use crate::{
    check::{Verdict, delivered, dollars, thousands},
    client::{Client, Customer},
    load::Load,
    status::Checker,
};

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Where everything is, in docker-compose.yml: a test tool's defaults.
const WALLET_DB: &str = "postgres://payments:payments@localhost:5432/wallet?sslmode=disable";
const TRANSFER_DB: &str = "postgres://payments:payments@localhost:5432/transfer?sslmode=disable";
const NATS_URL: &str = "nats://localhost:4222";

/// What each customer starts with: $50, in cents.
const DEPOSIT: i64 = 5000;

#[tokio::main]
async fn main() {
    let mut gateway = "http://localhost:8080".to_owned();
    let mut customers = 20_usize;
    let mut rate = 20_i64;
    let mut duration = Duration::from_secs(60);
    let mut settle = Duration::from_secs(3 * 60);
    let mut faults = String::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if !arg.starts_with('-') {
            eprintln!("chaos: unexpected argument {arg}");
            std::process::exit(2);
        }
        let flag = arg.trim_start_matches('-');
        let (name, inline) = match flag.split_once('=') {
            Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
            None => (flag.to_owned(), None),
        };
        let mut value = || -> Result<String, String> {
            if let Some(value) = inline.clone() {
                return Ok(value);
            }
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("-{name} needs a value"))
        };
        let result: Result<(), String> = (|| {
            match name.as_str() {
                "gateway" => gateway = value()?,
                "customers" => {
                    customers = value()?
                        .parse()
                        .map_err(|_| "-customers must be a number".to_owned())?
                }
                "rate" => {
                    rate = value()?
                        .parse()
                        .map_err(|_| "-rate must be a number".to_owned())?
                }
                "duration" => {
                    duration = parse_duration(&value()?)
                        .map_err(|_| "-duration is not a duration".to_owned())?
                }
                "settle" => {
                    settle = parse_duration(&value()?)
                        .map_err(|_| "-settle is not a duration".to_owned())?
                }
                "faults" => faults = value()?,
                "h" | "help" => {
                    println!(
                        "usage: chaos [-gateway URL] [-customers N] [-rate N] [-duration 1m] [-settle 3m] [-faults script]"
                    );
                    std::process::exit(0);
                }
                other => return Err(format!("unknown flag -{other}")),
            }
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("chaos: {error}");
            std::process::exit(2);
        }
        index += 1;
    }
    if customers < 2 || rate < 1 {
        eprintln!("chaos: -customers must be at least 2 and -rate at least 1");
        std::process::exit(2);
    }

    let stopped = Arc::new(AtomicBool::new(false));
    let signal_stop = stopped.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        signal_stop.store(true, Ordering::SeqCst);
    });

    let game = GameDay {
        client: match Client::new(&gateway) {
            Ok(client) => Arc::new(client),
            Err(error) => {
                eprintln!("chaos: {error}");
                std::process::exit(2);
            }
        },
        customers,
        rate,
        duration,
        settle,
        faults,
        start: Instant::now(),
    };
    match game.run(stopped).await {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(error) => {
            eprintln!("chaos: {error}");
            std::process::exit(2);
        }
    }
}

/// A game day is one run: customers, the load, the faults, and the checks.
struct GameDay {
    client: Arc<Client>,
    customers: usize,
    rate: i64,
    duration: Duration,
    settle: Duration,
    faults: String,
    start: Instant,
}

impl GameDay {
    /// Runs the game day, and reports whether every invariant held. An error
    /// means we couldn't tell.
    async fn run(&self, stopped: Arc<AtomicBool>) -> Result<bool, BoxError> {
        let checker = Checker::connect(
            &std::env::var("CHAOS_WALLET_DB").unwrap_or_else(|_| WALLET_DB.to_owned()),
            &std::env::var("CHAOS_TRANSFER_DB").unwrap_or_else(|_| TRANSFER_DB.to_owned()),
            &std::env::var("CHAOS_NATS_URL").unwrap_or_else(|_| NATS_URL.to_owned()),
        )
        .await?;
        let load = Arc::new(self.sign_up(&stopped).await?);

        self.print(format!(
            "sending {} transfers a second, for {:?}",
            self.rate, self.duration
        ));
        let mut tasks = JoinSet::new();
        {
            let load = load.clone();
            let stop = stopped.clone();
            let rate = self.rate;
            let duration = self.duration;
            tasks.spawn(async move {
                load.run(stop, rate, duration).await;
            });
        }
        if !self.faults.is_empty() {
            let faults = self.faults.clone();
            let stop = stopped.clone();
            tasks.spawn(async move {
                break_things(&faults, &stop).await;
            });
        }
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        while !tasks.is_empty() {
            tokio::select! {
                _ = tick.tick() => self.progress(&checker, &load).await,
                _ = tasks.join_next() => {}
            }
        }
        if stopped.load(Ordering::SeqCst) {
            return Err("interrupted".into());
        }
        self.print(format!(
            "load done: {} transfers sent, {} retries",
            thousands(load.started.load(Ordering::SeqCst)),
            thousands(self.client.retries.load(Ordering::SeqCst))
        ));

        let events = self.wait_to_settle(&checker, &load, &stopped).await?;
        let verdicts = checker.verdicts(&load, DEPOSIT).await?;
        self.print("waiting for the wallet's next reconciliation".to_owned());
        let rec = checker.reconciled(&stopped).await?;
        let mut all = verdicts;
        all.push(events);
        all.push(rec);
        Ok(scoreboard(&all))
    }

    /// Creates the customers, with $50 each, and one more, whose wallet is in euros.
    async fn sign_up(&self, stopped: &AtomicBool) -> Result<Load, BoxError> {
        let run = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        let mut customers = Vec::new();
        for i in 0..self.customers {
            let email = format!("chaos-{run}-{i}@example.com");
            let customer = self.client.sign_up(stopped, &email, "USD", DEPOSIT).await?;
            customers.push(customer);
        }
        let elsewhere = self
            .client
            .sign_up(stopped, &format!("chaos-{run}-eur@example.com"), "EUR", 0)
            .await?;
        println!(
            "{} customers with {} each, and a wallet in euros",
            self.customers,
            dollars(DEPOSIT)
        );
        Ok(Load {
            client: self.client.clone(),
            customers,
            elsewhere,
            sent: std::sync::Mutex::new(Vec::new()),
            started: std::sync::atomic::AtomicI64::new(0),
        })
    }

    /// Waits until every saga is over, and every event delivered.
    async fn wait_to_settle(
        &self,
        checker: &Checker,
        load: &Load,
        stopped: &AtomicBool,
    ) -> Result<Verdict, BoxError> {
        let deadline = Instant::now() + self.settle;
        let wallets = load.wallets();
        let mut iteration = 0_u64;
        loop {
            iteration += 1;
            let outcome: Result<(status::Status, i64, i64), BoxError> = async {
                let status = checker.status(&wallets).await?;
                let (consumers, pending) = checker.backlog().await?;
                Ok((status, consumers, pending))
            }
            .await;
            if let Ok((status, consumers, pending)) = &outcome
                && status.in_flight() == 0
                && status.outbox == 0
                && *pending == 0
            {
                self.print("settled".to_owned());
                return Ok(delivered(status.outbox, *consumers, *pending));
            }
            if Instant::now() >= deadline {
                let detail = match outcome {
                    Ok((status, _, pending)) => format!(
                        "{} in flight, {} events waiting",
                        status.in_flight(),
                        status.outbox + pending
                    ),
                    Err(error) => error.to_string(),
                };
                return Err(format!("not settled after {:?}: {detail}", self.settle).into());
            }
            if iteration % 5 == 0 {
                self.progress(checker, load).await;
            }
            if stopped.load(Ordering::SeqCst) {
                return Err("interrupted".into());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// Prints what the load has sent, where our transfers are, and how many
    /// events wait in the outboxes.
    async fn progress(&self, checker: &Checker, load: &Load) {
        let sent = format!(
            "sent {:4}  retried {:4}",
            load.started.load(Ordering::SeqCst),
            self.client.retries.load(Ordering::SeqCst)
        );
        let wallets = load.wallets();
        let outcome = tokio::time::timeout(Duration::from_secs(2), async {
            let status = checker.status(&wallets).await?;
            let (_, pending) = checker.backlog().await?;
            Ok::<_, BoxError>((status, pending))
        })
        .await;
        match outcome {
            Ok(Ok((status, pending))) => {
                let states = &status.states;
                let count = |state: &str| states.get(state).copied().unwrap_or(0);
                self.print(format!(
                    "{sent} │ in flight {:3}  completed {:4}  failed {:3}  reversed {:2} │ outbox {:3}",
                    status.in_flight(),
                    count("completed"),
                    count("failed"),
                    count("reversed"),
                    status.outbox + pending
                ));
            }
            Ok(Err(error)) => {
                let message = error.to_string();
                let short: String = message.chars().take(60).collect();
                self.print(format!("{sent} │ \x1b[31m{short}\x1b[0m"));
            }
            Err(_) => self.print(format!("{sent} │ \x1b[31mtimed out\x1b[0m")),
        }
    }

    fn print(&self, message: String) {
        println!("{:4.0}s  {message}", self.start.elapsed().as_secs_f64());
    }
}

/// Runs the faults script, and prints each line it prints, when it prints it,
/// in yellow.
async fn break_things(script: &str, stopped: &AtomicBool) {
    let child = tokio::process::Command::new("sh")
        .arg(script)
        .stdout(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            println!("\x1b[31mfaults: {error}\x1b[0m");
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.wait().await;
        return;
    };
    let mut lines = BufReader::new(stdout).lines();
    loop {
        if stopped.load(Ordering::SeqCst) {
            let _ = child.kill().await;
            break;
        }
        tokio::select! {
            line = lines.next_line() => {
                match line {
                    Ok(Some(line)) => println!("\x1b[33m{line}\x1b[0m"),
                    Ok(None) => break,
                    Err(error) => {
                        println!("\x1b[31mfaults: {error}\x1b[0m");
                        break;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
    if let Err(error) = child.wait().await {
        println!("\x1b[31mfaults: {error}\x1b[0m");
    }
}

/// Prints every verdict, and reports whether they all held.
fn scoreboard(verdicts: &[Verdict]) -> bool {
    println!();
    let mut ok = true;
    for verdict in verdicts {
        let mark = if verdict.ok {
            "\x1b[32m✓\x1b[0m"
        } else {
            ok = false;
            "\x1b[31m✗\x1b[0m"
        };
        println!("  {mark} {:<36} {}", verdict.promise, verdict.detail);
    }
    if ok {
        println!("\n  \x1b[1;32mNo money lost, made up, or moved twice.\x1b[0m");
    } else {
        println!("\n  \x1b[1;31mSomething doesn't add up.\x1b[0m");
    }
    ok
}

#[allow(dead_code)]
fn _assert_types(_: HashMap<String, i64>, _: Customer) {}
