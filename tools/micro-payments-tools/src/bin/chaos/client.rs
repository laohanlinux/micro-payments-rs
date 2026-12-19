use std::{
    sync::atomic::{AtomicI64, Ordering},
    time::Duration,
};

use rand::Rng as _;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug)]
pub enum ClientError {
    Api { status: u16, code: String },
    Http(reqwest::Error),
    Decode(reqwest::Error),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Api { status, code } => write!(f, "{status} {code}"),
            Self::Http(error) | Self::Decode(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl ClientError {
    /// Reports whether asking again won't change the answer.
    pub fn final_error(&self) -> bool {
        match self {
            Self::Api { status, code } => {
                !(*status >= 500 || *status == 429 || code == "request_in_progress")
            }
            Self::Http(_) => false,
            Self::Decode(_) => false,
        }
    }
}

/// A client that calls our API the way a careful client should: every write
/// has an idempotency key, and a write without a clear answer is sent again,
/// with the same key, until it gets one.
pub struct Client {
    base: String,
    http: reqwest::Client,
    pub retries: AtomicI64,
}

pub struct Request {
    pub path: String,
    pub token: String,
    pub key: String,
    pub body: Value,
}

impl Client {
    pub fn new(base: &str) -> Result<Self, reqwest::Error> {
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()?,
            retries: AtomicI64::new(0),
        })
    }

    /// Sends `request` once, and decodes a successful answer into `out`.
    /// Returns whether the API answered from an earlier try.
    async fn post(&self, request: &Request, out: Option<&mut Value>) -> Result<bool, ClientError> {
        let mut builder = self
            .http
            .post(format!("{}{}", self.base, request.path))
            .header("Content-Type", "application/json")
            .json(&request.body);
        if !request.token.is_empty() {
            builder = builder.header("Authorization", format!("Bearer {}", request.token));
        }
        if !request.key.is_empty() {
            builder = builder.header("Idempotency-Key", &request.key);
        }
        let response = builder.send().await.map_err(ClientError::Http)?;
        let status = response.status();
        if status.as_u16() >= 300 {
            let value: Value = response.json().await.unwrap_or(Value::Null);
            let code = value["error"]["code"].as_str().unwrap_or("").to_owned();
            return Err(ClientError::Api {
                status: status.as_u16(),
                code,
            });
        }
        let replayed = response
            .headers()
            .get("idempotent-replayed")
            .and_then(|value| value.to_str().ok())
            == Some("true");
        if let Some(out) = out {
            let value: Value = response.json().await.map_err(ClientError::Decode)?;
            *out = value;
        }
        Ok(replayed)
    }

    /// Posts `request` until the answer is final, always with the same key.
    pub async fn send(
        &self,
        stopped: &std::sync::atomic::AtomicBool,
        request: &Request,
        mut out: Option<&mut Value>,
    ) -> Result<bool, ClientError> {
        let mut wait_ms = 250_u64;
        loop {
            let result = self.post(request, out.as_deref_mut()).await;
            let final_answer = match &result {
                Ok(_) => true,
                Err(error) => error.final_error(),
            };
            if final_answer || stopped.load(Ordering::SeqCst) {
                return result;
            }
            self.retries.fetch_add(1, Ordering::SeqCst);
            let wait = if wait_ms > 0 {
                rand::rng().random_range(0..wait_ms)
            } else {
                0
            };
            tokio::time::sleep(Duration::from_millis(wait)).await;
            wait_ms = (wait_ms * 2).min(5_000);
        }
    }

    /// Sends `request` with a new idempotency key.
    pub async fn call(
        &self,
        stopped: &std::sync::atomic::AtomicBool,
        mut request: Request,
        out: Option<&mut Value>,
    ) -> Result<(), ClientError> {
        request.key = Uuid::new_v4().to_string();
        let mut sink = Value::Null;
        let target = out.unwrap_or(&mut sink);
        self.send(stopped, &request, Some(target)).await.map(|_| ())
    }

    /// Registers a user, signs in, opens a wallet in `currency`, and deposits
    /// `amount` into it, unless it's zero.
    pub async fn sign_up(
        &self,
        stopped: &std::sync::atomic::AtomicBool,
        email: &str,
        currency: &str,
        amount: i64,
    ) -> Result<Customer, Box<dyn std::error::Error + Send + Sync>> {
        let creds = json!({"email": email, "password": "correct horse battery staple"});
        let mut login = Value::Null;
        let mut wallet = Value::Null;
        self.call(
            stopped,
            Request {
                path: "/v1/auth/register".to_owned(),
                token: String::new(),
                key: String::new(),
                body: creds.clone(),
            },
            None,
        )
        .await?;
        self.call(
            stopped,
            Request {
                path: "/v1/auth/login".to_owned(),
                token: String::new(),
                key: String::new(),
                body: creds,
            },
            Some(&mut login),
        )
        .await?;
        let token = login["access_token"].as_str().unwrap_or("").to_owned();
        self.call(
            stopped,
            Request {
                path: "/v1/wallets".to_owned(),
                token: token.clone(),
                key: String::new(),
                body: json!({"currency": currency}),
            },
            Some(&mut wallet),
        )
        .await?;
        let wallet_id = wallet["id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| format!("sign up {email}: wallet has no id"))?;
        if amount > 0 {
            self.call(
                stopped,
                Request {
                    path: format!("/v1/wallets/{wallet_id}/deposits"),
                    token: token.clone(),
                    key: String::new(),
                    body: json!({"amount": amount, "currency": currency}),
                },
                None,
            )
            .await
            .map_err(|error| format!("sign up {email}: {error}"))?;
        }
        Ok(Customer {
            token,
            wallet: wallet_id,
        })
    }
}

#[derive(Clone)]
pub struct Customer {
    pub token: String,
    pub wallet: Uuid,
}

#[allow(dead_code)]
fn _assert_status(_: StatusCode) {}
