//! Admin service coverage: configuration and (later) HTTP behavior.

use std::collections::BTreeMap;

use payments_shared::platform::{ConfigError, config::Env};

fn load(vars: &BTreeMap<String, String>) -> Result<admin::Config, ConfigError> {
    let mut env = Env::new(|key: &str| vars.get(key).cloned());
    admin::config::load(&mut env)
}

fn defaults() -> BTreeMap<String, String> {
    BTreeMap::from([(
        "ADMIN_AUTH_PUBLIC_KEY_FILE".to_owned(),
        "key.pem".to_owned(),
    )])
}

#[test]
fn config_has_the_defaults() {
    let config = load(&defaults()).unwrap();
    assert_eq!(config.env, "development");
    assert_eq!(config.http_addr, ":8090");
    assert_eq!(config.metrics_addr, ":9086");
    assert_eq!(config.auth_addr, "dns:///localhost:9082");
    assert_eq!(config.transfer_addr, "dns:///localhost:9083");
    assert_eq!(config.public_key_file, "key.pem");
    assert_eq!(config.tls_dir, "secrets/tls/admin");
    assert_eq!(config.web_dir, "web/admin/dist");
    assert_eq!(config.public_origin, "http://localhost:5173");
    assert!(!config.cookie_secure);
    assert!(!config.trust_proxy);
    assert_eq!(config.login_limit, 10);
}

#[test]
fn production_defaults_to_json_logs_and_secure_cookies() {
    let mut vars = defaults();
    vars.insert("APP_ENV".to_owned(), "production".to_owned());
    let config = load(&vars).unwrap();
    assert_eq!(config.log_format, admin::config::LogFormat::Json);
    assert!(config.cookie_secure);
}

#[test]
fn config_reports_every_invalid_value() {
    let mut vars = defaults();
    vars.insert("ADMIN_LOGIN_LIMIT".to_owned(), "0".to_owned());
    vars.insert("ADMIN_PUBLIC_ORIGIN".to_owned(), "not a url".to_owned());
    vars.insert("LOG_LEVEL".to_owned(), "verbose".to_owned());
    let error = load(&vars).unwrap_err().to_string();
    for key in ["ADMIN_LOGIN_LIMIT:", "ADMIN_PUBLIC_ORIGIN:", "LOG_LEVEL:"] {
        assert!(error.contains(key), "{error:?} misses {key}");
    }

    let mut vars = defaults();
    vars.insert(
        "ADMIN_PUBLIC_ORIGIN".to_owned(),
        "https://admin.example.com/path".to_owned(),
    );
    assert!(load(&vars).is_err());
}

#[test]
fn public_origin_is_normalized_and_required_key_is_reported() {
    let mut vars = defaults();
    vars.insert(
        "ADMIN_PUBLIC_ORIGIN".to_owned(),
        "https://Admin.Example.com/".to_owned(),
    );
    let config = load(&vars).unwrap();
    assert_eq!(config.public_origin, "https://admin.example.com");

    let error = load(&BTreeMap::new()).unwrap_err().to_string();
    assert!(error.contains("ADMIN_AUTH_PUBLIC_KEY_FILE:"), "{error}");
}

// ---------- HTTP behavior ----------

use std::sync::{Arc, Mutex};

use axum::{
    Router,
    body::Body,
    http::{Method, Request, Response, StatusCode, header},
};
use chrono::Utc;
use ed25519_dalek::SigningKey;
use ed25519_dalek::pkcs8::EncodePrivateKey as _;
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use payments_shared::{
    platform::{
        authn::{self, AUDIENCE, ISSUER, Verifier},
        errors::{AppError, ErrorCode},
        rpc,
    },
    proto::generated::{
        auth::v1 as auth_pb,
        services::{
            AuthServiceClient, AuthServiceService, TransferServiceClient, TransferServiceService,
            register_auth_service, register_transfer_service,
        },
        transfer::v1 as transfer_pb,
    },
};
use rust_micro::{
    broker::memory::MemoryBroker, cmd::Config as MicroConfig, registry::memory::MemoryRegistry,
    service::Service as MicroService, transport::memory::MemoryTransport,
};
use serde::Serialize;
use serde_json::{Value, json};
use tower::ServiceExt as _;
use uuid::Uuid;

const ORIGIN: &str = "http://localhost:5173";

#[derive(Clone)]
struct TestSigner {
    encoding: EncodingKey,
    public_key: [u8; 32],
    key_id: String,
}

impl TestSigner {
    fn new() -> Self {
        let signing = SigningKey::from_bytes(&[7_u8; 32]);
        let public_key = signing.verifying_key().to_bytes();
        let der = signing.to_pkcs8_der().unwrap();
        Self {
            encoding: EncodingKey::from_ed_der(der.as_bytes()),
            key_id: authn::key_id(&public_key),
            public_key,
        }
    }

    fn verifier(&self) -> Verifier {
        Verifier::from_public_key(&self.public_key).unwrap()
    }

    fn issue(&self, id: Uuid, roles: &[String]) -> String {
        let now = Utc::now();
        let claims = TestClaims {
            iss: ISSUER,
            sub: id.to_string(),
            aud: vec![AUDIENCE],
            iat: now.timestamp(),
            exp: (now + chrono::Duration::minutes(15)).timestamp(),
            jti: Uuid::new_v4().to_string(),
            roles: (!roles.is_empty()).then(|| roles.to_vec()),
        };
        let mut header = Header::new(Algorithm::EdDSA);
        header.kid = Some(self.key_id.clone());
        encode(&header, &claims, &self.encoding).unwrap()
    }
}

#[derive(Serialize)]
struct TestClaims {
    iss: &'static str,
    sub: String,
    aud: Vec<&'static str>,
    iat: i64,
    exp: i64,
    jti: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    roles: Option<Vec<String>>,
}

fn auth_error<T: rpc::HasResult + Default>(error: AppError) -> rust_micro::Result<T> {
    rpc::finish(Err(error), "auth")
}

#[derive(Clone, Debug)]
struct FakeUser {
    id: Uuid,
    email: String,
    roles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AuditFilterCall {
    action: String,
    from: Option<i64>,
    to: Option<i64>,
}

struct FakeAuth {
    signer: TestSigner,
    users: Mutex<Vec<FakeUser>>,
    access: Mutex<std::collections::HashMap<String, FakeUser>>,
    refresh: Mutex<std::collections::HashMap<String, FakeUser>>,
    logged_out: Mutex<Vec<String>>,
    counter: Mutex<u64>,
    role_overrides: Mutex<std::collections::HashMap<String, Vec<String>>>,
    list_seen: Mutex<Vec<(String, String, String, i32)>>,
    set_seen: Mutex<Vec<(String, String, Vec<String>)>>,
    audit_seen: Mutex<Vec<(String, String, String, i32)>>,
    audit_filters_seen: Mutex<Vec<AuditFilterCall>>,
    list_roles_seen: Mutex<Vec<String>>,
}

impl FakeAuth {
    fn new(signer: TestSigner) -> Self {
        Self {
            signer,
            users: Mutex::new(Vec::new()),
            access: Mutex::new(std::collections::HashMap::new()),
            refresh: Mutex::new(std::collections::HashMap::new()),
            logged_out: Mutex::new(Vec::new()),
            counter: Mutex::new(0),
            role_overrides: Mutex::new(std::collections::HashMap::new()),
            list_seen: Mutex::new(Vec::new()),
            set_seen: Mutex::new(Vec::new()),
            audit_seen: Mutex::new(Vec::new()),
            audit_filters_seen: Mutex::new(Vec::new()),
            list_roles_seen: Mutex::new(Vec::new()),
        }
    }

    fn identify(&self, email: &str) -> FakeUser {
        let roles = match email {
            "admin@example.com" => vec!["admin".to_owned()],
            "reviewer@example.com" => vec!["reviewer".to_owned()],
            "both@example.com" => vec!["admin".to_owned(), "reviewer".to_owned()],
            "nobody@example.com" => Vec::new(),
            other => {
                if let Some(user) = self.users.lock().unwrap().iter().find(|u| u.email == other) {
                    return user.clone();
                }
                vec!["reviewer".to_owned()]
            }
        };
        let user = FakeUser {
            id: Uuid::new_v4(),
            email: email.to_owned(),
            roles,
        };
        self.users.lock().unwrap().push(user.clone());
        user
    }

    fn issue_tokens(&self, user: &FakeUser) -> auth_pb::Tokens {
        let mut counter = self.counter.lock().unwrap();
        *counter += 1;
        let n = *counter;
        let access = self.signer.issue(user.id, &user.roles);
        let refresh = format!("refresh-{n}");
        self.access
            .lock()
            .unwrap()
            .insert(access.clone(), user.clone());
        self.refresh
            .lock()
            .unwrap()
            .insert(refresh.clone(), user.clone());
        auth_pb::Tokens {
            access_token: access,
            expires_in: 900,
            refresh_token: refresh,
        }
    }

    fn auth_header(&self, ctx: &rust_micro::Context) -> String {
        ctx.value("authorization")
            .or_else(|| ctx.value("Authorization"))
            .unwrap_or("")
            .to_owned()
    }

    fn bearer_user(&self, ctx: &rust_micro::Context) -> Option<FakeUser> {
        let header = self.auth_header(ctx);
        let token = authn::bearer(&header);
        self.access.lock().unwrap().get(token).cloned()
    }
}

#[rust_micro::async_trait]
impl AuthServiceService for FakeAuth {
    async fn register(
        &self,
        _ctx: rust_micro::Context,
        request: auth_pb::RegisterRequest,
    ) -> rust_micro::Result<auth_pb::RegisterResponse> {
        let user = self.identify(&request.email);
        Ok(auth_pb::RegisterResponse {
            user: Some(auth_pb::User {
                id: user.id.to_string(),
                email: user.email,
                created_at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_000,
                    nanos: 0,
                }),
            }),
            result: None,
        })
    }

    async fn login(
        &self,
        _ctx: rust_micro::Context,
        request: auth_pb::LoginRequest,
    ) -> rust_micro::Result<auth_pb::LoginResponse> {
        if request.email == "bad@example.com" {
            return auth_error(AppError::unauthenticated().detail("invalid email or password"));
        }
        let user = self.identify(&request.email);
        Ok(auth_pb::LoginResponse {
            tokens: Some(self.issue_tokens(&user)),
            result: None,
        })
    }

    async fn refresh(
        &self,
        _ctx: rust_micro::Context,
        request: auth_pb::RefreshRequest,
    ) -> rust_micro::Result<auth_pb::RefreshResponse> {
        let Some(mut user) = self.refresh.lock().unwrap().remove(&request.refresh_token) else {
            return auth_error(AppError::unauthenticated().detail("invalid refresh token"));
        };
        if let Some(roles) = self
            .role_overrides
            .lock()
            .unwrap()
            .get(&user.email)
            .cloned()
        {
            user.roles = roles;
        }
        Ok(auth_pb::RefreshResponse {
            tokens: Some(self.issue_tokens(&user)),
            result: None,
        })
    }

    async fn logout(
        &self,
        _ctx: rust_micro::Context,
        request: auth_pb::LogoutRequest,
    ) -> rust_micro::Result<auth_pb::LogoutResponse> {
        self.logged_out
            .lock()
            .unwrap()
            .push(request.refresh_token.clone());
        self.refresh.lock().unwrap().remove(&request.refresh_token);
        Ok(auth_pb::LogoutResponse { result: None })
    }

    async fn me(
        &self,
        ctx: rust_micro::Context,
        _request: auth_pb::MeRequest,
    ) -> rust_micro::Result<auth_pb::MeResponse> {
        let Some(user) = self.bearer_user(&ctx) else {
            return auth_error(authn::missing_token());
        };
        Ok(auth_pb::MeResponse {
            user: Some(auth_pb::User {
                id: user.id.to_string(),
                email: user.email,
                created_at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_000,
                    nanos: 0,
                }),
            }),
            result: None,
        })
    }

    async fn get_user(
        &self,
        _ctx: rust_micro::Context,
        _request: auth_pb::GetUserRequest,
    ) -> rust_micro::Result<auth_pb::GetUserResponse> {
        Ok(auth_pb::GetUserResponse::default())
    }

    async fn list_users(
        &self,
        ctx: rust_micro::Context,
        request: auth_pb::ListUsersRequest,
    ) -> rust_micro::Result<auth_pb::ListUsersResponse> {
        let token = self.auth_header(&ctx);
        self.list_seen.lock().unwrap().push((
            token,
            request.query.clone(),
            request.cursor.clone(),
            request.limit,
        ));
        self.list_roles_seen
            .lock()
            .unwrap()
            .push(request.role.clone());
        if request.query == "revoked" {
            return auth_error(AppError::forbidden().detail("only an admin may do this"));
        }
        if request.role == "bad" {
            let mut validation = payments_shared::platform::errors::Validation::new();
            validation.add("role", "must be admin, reviewer, or none");
            return auth_error(validation.finish().unwrap());
        }
        let created_at = Some(prost_types::Timestamp {
            seconds: 1_700_000_000,
            nanos: 0,
        });
        let all = vec![
            auth_pb::AdminUser {
                id: "11111111-1111-4111-8111-111111111111".to_owned(),
                email: "alice@example.com".to_owned(),
                roles: vec!["admin".to_owned()],
                created_at,
            },
            auth_pb::AdminUser {
                id: "22222222-2222-4222-8222-222222222222".to_owned(),
                email: "bob@example.com".to_owned(),
                roles: vec!["reviewer".to_owned()],
                created_at,
            },
        ];
        let role = request.role.as_str();
        let filtered: Vec<_> = all
            .into_iter()
            .filter(|user| {
                let matches_query = request.query.is_empty()
                    || user
                        .email
                        .to_lowercase()
                        .contains(&request.query.to_lowercase());
                let matches_role = role.is_empty()
                    || (role == "none" && user.roles.is_empty())
                    || user.roles.iter().any(|value| value == role);
                matches_query && matches_role
            })
            .collect();
        let limit = if request.limit == 0 {
            20
        } else {
            request.limit as usize
        };
        let has_more = filtered.len() > limit;
        let users: Vec<_> = filtered.into_iter().take(limit).collect();
        Ok(auth_pb::ListUsersResponse {
            users,
            next_cursor: if has_more {
                "next-user".to_owned()
            } else {
                String::new()
            },
            result: None,
        })
    }

    async fn set_user_roles(
        &self,
        ctx: rust_micro::Context,
        request: auth_pb::SetUserRolesRequest,
    ) -> rust_micro::Result<auth_pb::SetUserRolesResponse> {
        let token = self.auth_header(&ctx);
        self.set_seen
            .lock()
            .unwrap()
            .push((token, request.user_id.clone(), request.roles.clone()));
        if request.user_id == "forbidden" {
            return auth_error(AppError::forbidden().detail("only an admin may do this"));
        }
        if request.user_id == "missing" {
            return auth_error(AppError::not_found_message("user not found"));
        }
        if request.roles.iter().any(|role| role == "bad") {
            let mut validation = payments_shared::platform::errors::Validation::new();
            validation.add("roles", "unknown role bad");
            return auth_error(validation.finish().unwrap());
        }
        Ok(auth_pb::SetUserRolesResponse {
            user: Some(auth_pb::AdminUser {
                id: request.user_id,
                email: "alice@example.com".to_owned(),
                roles: request.roles,
                created_at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_000,
                    nanos: 0,
                }),
            }),
            result: None,
        })
    }

    async fn list_audit_log(
        &self,
        ctx: rust_micro::Context,
        request: auth_pb::ListAuditLogRequest,
    ) -> rust_micro::Result<auth_pb::ListAuditLogResponse> {
        let token = self.auth_header(&ctx);
        self.audit_seen.lock().unwrap().push((
            token,
            request.query.clone(),
            request.cursor.clone(),
            request.limit,
        ));
        self.audit_filters_seen
            .lock()
            .unwrap()
            .push(AuditFilterCall {
                action: request.action.clone(),
                from: request.from.map(|value| value.seconds),
                to: request.to.map(|value| value.seconds),
            });
        if request.query == "forbidden" {
            return auth_error(AppError::forbidden().detail("only an admin may do this"));
        }
        Ok(auth_pb::ListAuditLogResponse {
            entries: vec![auth_pb::AuditLogEntry {
                id: 7,
                at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_200,
                    nanos: 0,
                }),
                actor: "admin-1".to_owned(),
                action: "user.roles.set".to_owned(),
                target: "user-2".to_owned(),
                details: r#"{"before":["reviewer"],"after":["admin","reviewer"]}"#.to_owned(),
                client: "admin".to_owned(),
                request_id: "req-audit".to_owned(),
                trace_id: "trace-audit".to_owned(),
            }],
            next_cursor: "next-auth-audit".to_owned(),
            result: None,
        })
    }
}

type TransferHistoryCall = (String, String, String, String, i32);

#[derive(Default)]
struct FakeTransfer {
    list_seen: Mutex<Vec<(String, String, i32)>>,
    action_seen: Mutex<Vec<(String, String, String, String)>>,
    detail_seen: Mutex<Vec<(String, String)>>,
    audit_seen: Mutex<Vec<(String, String, String, i32)>>,
    audit_filters_seen: Mutex<Vec<AuditFilterCall>>,
    history_seen: Mutex<Vec<TransferHistoryCall>>,
}

fn transfer_error<T: rpc::HasResult + Default>(error: AppError) -> rust_micro::Result<T> {
    rpc::finish(Err(error), "transfer")
}

fn transfer_message(id: &str, state: &str, failure_reason: &str) -> transfer_pb::Transfer {
    transfer_pb::Transfer {
        id: id.to_owned(),
        from_wallet_id: "33333333-3333-4333-8333-333333333333".to_owned(),
        to_wallet_id: "44444444-4444-4444-8444-444444444444".to_owned(),
        amount: 1500,
        currency: "USD".to_owned(),
        state: state.to_owned(),
        failure_reason: failure_reason.to_owned(),
        created_at: Some(prost_types::Timestamp {
            seconds: 1_700_000_000,
            nanos: 0,
        }),
        updated_at: Some(prost_types::Timestamp {
            seconds: 1_700_000_100,
            nanos: 0,
        }),
    }
}

#[rust_micro::async_trait]
impl TransferServiceService for FakeTransfer {
    async fn create_transfer(
        &self,
        _ctx: rust_micro::Context,
        _request: transfer_pb::CreateTransferRequest,
    ) -> rust_micro::Result<transfer_pb::CreateTransferResponse> {
        Ok(transfer_pb::CreateTransferResponse::default())
    }

    async fn get_transfer(
        &self,
        _ctx: rust_micro::Context,
        _request: transfer_pb::GetTransferRequest,
    ) -> rust_micro::Result<transfer_pb::GetTransferResponse> {
        Ok(transfer_pb::GetTransferResponse::default())
    }

    async fn approve_transfer(
        &self,
        ctx: rust_micro::Context,
        request: transfer_pb::ApproveTransferRequest,
    ) -> rust_micro::Result<transfer_pb::ApproveTransferResponse> {
        let token = ctx
            .value("authorization")
            .or_else(|| ctx.value("Authorization"))
            .unwrap_or("")
            .to_owned();
        self.action_seen.lock().unwrap().push((
            "approve".to_owned(),
            token,
            request.transfer_id.clone(),
            request.note.clone(),
        ));
        match request.transfer_id.as_str() {
            "conflict" => transfer_error(AppError::conflict().detail("transfer is not in review")),
            "forbidden" => {
                transfer_error(AppError::forbidden().detail("only a reviewer may do this"))
            }
            _ => Ok(transfer_pb::ApproveTransferResponse {
                transfer: Some(transfer_message(&request.transfer_id, "funds_held", "")),
                result: None,
            }),
        }
    }

    async fn reject_transfer(
        &self,
        ctx: rust_micro::Context,
        request: transfer_pb::RejectTransferRequest,
    ) -> rust_micro::Result<transfer_pb::RejectTransferResponse> {
        let token = ctx
            .value("authorization")
            .or_else(|| ctx.value("Authorization"))
            .unwrap_or("")
            .to_owned();
        self.action_seen.lock().unwrap().push((
            "reject".to_owned(),
            token,
            request.transfer_id.clone(),
            request.note.clone(),
        ));
        Ok(transfer_pb::RejectTransferResponse {
            transfer: Some(transfer_message(
                &request.transfer_id,
                "compensating",
                "review_rejected",
            )),
            result: None,
        })
    }

    async fn list_review_transfers(
        &self,
        ctx: rust_micro::Context,
        request: transfer_pb::ListReviewTransfersRequest,
    ) -> rust_micro::Result<transfer_pb::ListReviewTransfersResponse> {
        let token = ctx
            .value("authorization")
            .or_else(|| ctx.value("Authorization"))
            .unwrap_or("")
            .to_owned();
        self.list_seen
            .lock()
            .unwrap()
            .push((token, request.cursor.clone(), request.limit));
        Ok(transfer_pb::ListReviewTransfersResponse {
            transfers: vec![transfer_pb::ReviewTransfer {
                transfer: Some(transfer_message(
                    "55555555-5555-4555-8555-555555555555",
                    "in_review",
                    "",
                )),
                user_id: "66666666-6666-4666-8666-666666666666".to_owned(),
                risk_reasons: vec!["high amount".to_owned()],
                review_requested_at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_200,
                    nanos: 0,
                }),
            }],
            next_cursor: "next-review".to_owned(),
            result: None,
        })
    }

    async fn list_transfers(
        &self,
        ctx: rust_micro::Context,
        request: transfer_pb::ListTransfersRequest,
    ) -> rust_micro::Result<transfer_pb::ListTransfersResponse> {
        let token = ctx
            .value("authorization")
            .or_else(|| ctx.value("Authorization"))
            .unwrap_or("")
            .to_owned();
        self.history_seen.lock().unwrap().push((
            token,
            request.state.clone(),
            request.user_id.clone(),
            request.cursor.clone(),
            request.limit,
        ));
        let mut validation = payments_shared::platform::errors::Validation::new();
        if request.state == "bad" {
            validation.add("state", "must be a known transfer state");
        }
        if request.user_id == "bad" {
            validation.add("user_id", "must be a user ID");
        }
        if let Some(error) = validation.finish() {
            return transfer_error(error);
        }
        let state = if request.state.is_empty() {
            "completed".to_owned()
        } else {
            request.state.clone()
        };
        let user_id = if request.user_id.is_empty() {
            "66666666-6666-4666-8666-666666666666".to_owned()
        } else {
            request.user_id.clone()
        };
        Ok(transfer_pb::ListTransfersResponse {
            transfers: vec![transfer_pb::ReviewTransfer {
                transfer: Some(transfer_message(
                    "77777777-7777-4777-8777-777777777777",
                    &state,
                    "",
                )),
                user_id,
                risk_reasons: vec!["manual review".to_owned()],
                review_requested_at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_400,
                    nanos: 0,
                }),
            }],
            next_cursor: "next-history".to_owned(),
            result: None,
        })
    }

    async fn get_review_transfer_detail(
        &self,
        ctx: rust_micro::Context,
        request: transfer_pb::GetReviewTransferDetailRequest,
    ) -> rust_micro::Result<transfer_pb::GetReviewTransferDetailResponse> {
        let token = ctx
            .value("authorization")
            .or_else(|| ctx.value("Authorization"))
            .unwrap_or("")
            .to_owned();
        self.detail_seen
            .lock()
            .unwrap()
            .push((token, request.transfer_id.clone()));
        match request.transfer_id.as_str() {
            "missing" => transfer_error(AppError::not_found_message("transfer not found")),
            "forbidden" => {
                transfer_error(AppError::forbidden().detail("only a reviewer may do this"))
            }
            _ => Ok(transfer_pb::GetReviewTransferDetailResponse {
                detail: Some(transfer_pb::ReviewTransferDetail {
                    transfer: Some(transfer_message(&request.transfer_id, "in_review", "")),
                    user_id: "66666666-6666-4666-8666-666666666666".to_owned(),
                    risk_reasons: vec!["high amount".to_owned()],
                    review_requested_at: Some(prost_types::Timestamp {
                        seconds: 1_700_000_200,
                        nanos: 0,
                    }),
                    risk_decisions: vec![
                        transfer_pb::RiskDecision {
                            decision: "review".to_owned(),
                            reasons: vec!["high amount".to_owned()],
                            decided_by: "risk engine".to_owned(),
                            note: String::new(),
                            created_at: Some(prost_types::Timestamp {
                                seconds: 1_700_000_100,
                                nanos: 0,
                            }),
                        },
                        transfer_pb::RiskDecision {
                            decision: "approve".to_owned(),
                            reasons: Vec::new(),
                            decided_by: "reviewer-1".to_owned(),
                            note: "called Alice".to_owned(),
                            created_at: Some(prost_types::Timestamp {
                                seconds: 1_700_000_300,
                                nanos: 0,
                            }),
                        },
                    ],
                    steps: vec![transfer_pb::TransferStep {
                        step: "hold".to_owned(),
                        outcome: "succeeded".to_owned(),
                        detail: String::new(),
                        created_at: Some(prost_types::Timestamp {
                            seconds: 1_700_000_050,
                            nanos: 0,
                        }),
                    }],
                }),
                result: None,
            }),
        }
    }

    async fn list_audit_log(
        &self,
        ctx: rust_micro::Context,
        request: transfer_pb::ListAuditLogRequest,
    ) -> rust_micro::Result<transfer_pb::ListAuditLogResponse> {
        let token = ctx
            .value("authorization")
            .or_else(|| ctx.value("Authorization"))
            .unwrap_or("")
            .to_owned();
        self.audit_seen.lock().unwrap().push((
            token,
            request.query.clone(),
            request.cursor.clone(),
            request.limit,
        ));
        self.audit_filters_seen
            .lock()
            .unwrap()
            .push(AuditFilterCall {
                action: request.action.clone(),
                from: request.from.map(|value| value.seconds),
                to: request.to.map(|value| value.seconds),
            });
        if request.query == "forbidden" {
            return transfer_error(AppError::forbidden().detail("only an admin may do this"));
        }
        Ok(transfer_pb::ListAuditLogResponse {
            entries: vec![transfer_pb::AuditLogEntry {
                id: 9,
                at: Some(prost_types::Timestamp {
                    seconds: 1_700_000_300,
                    nanos: 0,
                }),
                actor: "reviewer-1".to_owned(),
                action: "transfer.approve".to_owned(),
                target: "55555555-5555-4555-8555-555555555555".to_owned(),
                details: r#"{"note":"called Alice","amount":1500,"currency":"USD"}"#.to_owned(),
                client: "admin".to_owned(),
                request_id: "req-review".to_owned(),
                trace_id: "trace-review".to_owned(),
            }],
            next_cursor: "next-transfer-audit".to_owned(),
            result: None,
        })
    }
}

async fn start_fake_transfer(fake: Arc<FakeTransfer>) -> (MicroService, TransferServiceClient) {
    let rpc = MicroService::builder()
        .name("transfer")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    register_transfer_service(rpc.server(), fake).unwrap();
    rpc.start().await.unwrap();
    let client = TransferServiceClient::new(rpc.client().clone(), "transfer");
    (rpc, client)
}

async fn start_fake_auth(fake: Arc<FakeAuth>) -> (MicroService, AuthServiceClient) {
    let rpc = MicroService::builder()
        .name("auth")
        .registry(Arc::new(MemoryRegistry::new()))
        .transport(Arc::new(MemoryTransport::new()))
        .broker(Arc::new(MemoryBroker::new()))
        .from_config(MicroConfig {
            server_address: "127.0.0.1:0".to_owned(),
            ..MicroConfig::default()
        })
        .build()
        .unwrap();
    register_auth_service(rpc.server(), fake).unwrap();
    rpc.start().await.unwrap();
    let client = AuthServiceClient::new(rpc.client().clone(), "auth");
    (rpc, client)
}

struct TestWeb {
    dir: std::path::PathBuf,
}

impl TestWeb {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("admin-web-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(
            dir.join("index.html"),
            "<!doctype html><title>Admin</title>",
        )
        .unwrap();
        std::fs::write(dir.join("assets/app-abc.js"), "console.log('admin');").unwrap();
        Self { dir }
    }
}

impl Drop for TestWeb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Harness {
    router: Router,
    fake: Arc<FakeAuth>,
    fake_transfer: Arc<FakeTransfer>,
    _web: TestWeb,
    _auth_rpc: MicroService,
    _transfer_rpc: MicroService,
}

async fn harness(login_limit: i64, trust_proxy: bool) -> Harness {
    let signer = TestSigner::new();
    let fake = Arc::new(FakeAuth::new(signer.clone()));
    let (auth_rpc, auth_client) = start_fake_auth(fake.clone()).await;
    let fake_transfer = Arc::new(FakeTransfer::default());
    let (transfer_rpc, transfer_client) = start_fake_transfer(fake_transfer.clone()).await;
    let web = TestWeb::new();
    let router = admin::new(admin::AdminConfig {
        auth: Some(auth_client),
        transfer: Some(transfer_client),
        verifier: Some(signer.verifier()),
        public_origin: ORIGIN.to_owned(),
        cookie_secure: false,
        trust_proxy,
        login_limit,
        web_dir: web.dir.clone(),
    });
    Harness {
        router,
        fake,
        fake_transfer,
        _web: web,
        _auth_rpc: auth_rpc,
        _transfer_rpc: transfer_rpc,
    }
}

fn login_request(email: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/api/session")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"email": email, "password": "correct horse battery staple"}).to_string(),
        ))
        .unwrap()
}

async fn send(router: &Router, request: Request<Body>) -> Response<Body> {
    router.clone().oneshot(request).await.unwrap()
}

async fn json_body(response: Response<Body>) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

struct CookieJar {
    pairs: std::collections::HashMap<String, String>,
    raw: Vec<String>,
}

impl CookieJar {
    fn from_response(response: &Response<Body>) -> Self {
        let mut pairs = std::collections::HashMap::new();
        let mut raw = Vec::new();
        for value in response.headers().get_all(header::SET_COOKIE) {
            let text = value.to_str().unwrap().to_owned();
            let pair = text.split(';').next().unwrap().to_owned();
            let (name, value) = pair.split_once('=').unwrap();
            pairs.insert(name.to_owned(), value.to_owned());
            raw.push(text);
        }
        Self { pairs, raw }
    }

    fn header(&self) -> String {
        self.pairs
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.pairs.get(name).map(String::as_str)
    }
}

async fn login(router: &Router, email: &str) -> CookieJar {
    let response = send(router, login_request(email)).await;
    assert_eq!(response.status(), StatusCode::OK);
    CookieJar::from_response(&response)
}

#[tokio::test]
async fn login_sets_strict_http_only_cookies_and_session_returns_user() {
    let h = harness(10, false).await;
    let response = send(&h.router, login_request("admin@example.com")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    assert_eq!(
        response.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert!(response.headers().get("content-security-policy").is_some());
    let jar = CookieJar::from_response(&response);
    let access = jar
        .raw
        .iter()
        .find(|c| c.starts_with("admin_access="))
        .unwrap();
    let refresh = jar
        .raw
        .iter()
        .find(|c| c.starts_with("admin_refresh="))
        .unwrap();
    let csrf = jar
        .raw
        .iter()
        .find(|c| c.starts_with("admin_csrf="))
        .unwrap();
    for cookie in [access, refresh, csrf] {
        assert!(cookie.contains("SameSite=Strict"), "{cookie}");
        assert!(!cookie.contains("Secure"), "{cookie}");
    }
    assert!(access.contains("HttpOnly"), "{access}");
    assert!(access.contains("Path=/;"), "{access}");
    assert!(refresh.contains("HttpOnly"), "{refresh}");
    assert!(refresh.contains("Path=/api/session"), "{refresh}");
    assert!(!csrf.contains("HttpOnly"), "{csrf}");
    assert!(!csrf.contains("Secure"), "{csrf}");
    assert!(jar.pairs.contains_key("admin_access"));
    assert!(jar.pairs.contains_key("admin_refresh"));
    assert!(jar.pairs.contains_key("admin_csrf"));

    let body = json_body(response).await;
    assert_eq!(body["user"]["email"], "admin@example.com");
    assert_eq!(body["user"]["roles"], json!(["admin"]));

    let session = send(
        &h.router,
        Request::builder()
            .uri("/api/session")
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, jar.header())
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);
    let body = json_body(session).await;
    assert_eq!(body["user"]["email"], "admin@example.com");
    assert_eq!(body["user"]["roles"], json!(["admin"]));

    let anonymous = send(
        &h.router,
        Request::builder()
            .uri("/api/session")
            .header(header::ORIGIN, ORIGIN)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_rejects_users_without_console_roles_and_revokes_them() {
    let h = harness(10, false).await;
    let response = send(&h.router, login_request("nobody@example.com")).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(CookieJar::from_response(&response).pairs.is_empty());
    assert!(!h.fake.logged_out.lock().unwrap().is_empty());
    assert_eq!(
        json_body(response).await["error"]["code"],
        ErrorCode::Forbidden.code()
    );
}

#[tokio::test]
async fn login_requires_origin_rejects_bad_json_and_limits_attempts() {
    let h = harness(10, false).await;
    let no_origin = Request::builder()
        .method(Method::POST)
        .uri("/api/session")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(request_body()))
        .unwrap();
    let response = send(&h.router, no_origin).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let wrong_origin = Request::builder()
        .method(Method::POST)
        .uri("/api/session")
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(request_body()))
        .unwrap();
    assert_eq!(
        send(&h.router, wrong_origin).await.status(),
        StatusCode::FORBIDDEN
    );

    let bad_json = Request::builder()
        .method(Method::POST)
        .uri("/api/session")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"email":"admin@example.com","extra":1}"#))
        .unwrap();
    let response = send(&h.router, bad_json).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json_body(response).await["error"]["code"],
        ErrorCode::BadRequest.code()
    );

    let limited = harness(1, false).await;
    assert_eq!(
        send(&limited.router, login_request("admin@example.com"))
            .await
            .status(),
        StatusCode::OK
    );
    let response = send(&limited.router, login_request("admin@example.com")).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        json_body(response).await["error"]["code"],
        ErrorCode::RateLimited.code()
    );
}

fn request_body() -> String {
    json!({"email": "admin@example.com", "password": "correct horse battery staple"}).to_string()
}

#[tokio::test]
async fn login_limiter_uses_forwarded_ip_only_when_trusted() {
    let h = harness(1, true).await;
    let login_from = |ip: &str| {
        let mut request = login_request("admin@example.com");
        request.headers_mut().insert(
            "x-forwarded-for",
            header::HeaderValue::from_str(ip).unwrap(),
        );
        request
    };
    assert_eq!(
        send(&h.router, login_from("203.0.113.1")).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        send(&h.router, login_from("203.0.113.2")).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        send(&h.router, login_from("203.0.113.1")).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn refresh_requires_csrf_rotates_cookies_and_logout_clears_them() {
    let h = harness(10, false).await;
    let jar = login(&h.router, "reviewer@example.com").await;

    let no_csrf = Request::builder()
        .method(Method::POST)
        .uri("/api/session/refresh")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, jar.header())
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        send(&h.router, no_csrf).await.status(),
        StatusCode::FORBIDDEN
    );

    let refreshed = send(
        &h.router,
        Request::builder()
            .method(Method::POST)
            .uri("/api/session/refresh")
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, jar.header())
            .header("x-csrf-token", jar.get("admin_csrf").unwrap())
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(refreshed.status(), StatusCode::OK);
    let new_jar = CookieJar::from_response(&refreshed);
    assert!(new_jar.pairs.contains_key("admin_access"));
    assert!(new_jar.pairs.contains_key("admin_refresh"));
    assert_ne!(
        jar.get("admin_refresh").unwrap(),
        new_jar.get("admin_refresh").unwrap()
    );
    assert!(new_jar.get("admin_csrf").is_none());
    assert_eq!(
        json_body(refreshed).await["user"]["roles"],
        json!(["reviewer"])
    );

    let reused = Request::builder()
        .method(Method::POST)
        .uri("/api/session/refresh")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, jar.header())
        .header("x-csrf-token", jar.get("admin_csrf").unwrap())
        .body(Body::empty())
        .unwrap();
    let response = send(&h.router, reused).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let cleared = CookieJar::from_response(&response);
    assert!(
        cleared
            .raw
            .iter()
            .any(|c| c.contains("admin_access=;") && c.contains("Max-Age=0"))
    );

    let mut logout = Request::builder()
        .method(Method::POST)
        .uri("/api/session/logout")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, new_jar.header())
        .header(
            "x-csrf-token",
            new_jar
                .get("admin_csrf")
                .unwrap_or(jar.get("admin_csrf").unwrap()),
        )
        .body(Body::empty())
        .unwrap();
    if new_jar.get("admin_csrf").is_none() {
        let mut combined = new_jar.header();
        combined.push_str(&format!("; admin_csrf={}", jar.get("admin_csrf").unwrap()));
        logout
            .headers_mut()
            .insert(header::COOKIE, combined.parse().unwrap());
    }
    let response = send(&h.router, logout).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let cleared = CookieJar::from_response(&response);
    for name in ["admin_access", "admin_refresh", "admin_csrf"] {
        assert!(
            cleared
                .raw
                .iter()
                .any(|c| c.starts_with(&format!("{name}=;")) && c.contains("Max-Age=0")),
            "{name}: {:?}",
            cleared.raw
        );
    }
    assert!(!h.fake.logged_out.lock().unwrap().is_empty());
}

#[tokio::test]
async fn static_files_serve_spa_and_assets_but_reject_traversal() {
    let h = harness(10, false).await;
    let index = send(
        &h.router,
        Request::builder().uri("/").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(index.status(), StatusCode::OK);
    assert_eq!(
        index.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/html; charset=utf-8"
    );
    assert_eq!(
        index.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let bytes = index.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&bytes).contains("Admin"));

    let asset = send(
        &h.router,
        Request::builder()
            .uri("/assets/app-abc.js")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(asset.status(), StatusCode::OK);
    assert_eq!(
        asset.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/javascript; charset=utf-8"
    );
    assert!(
        asset
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("immutable")
    );

    let spa = send(
        &h.router,
        Request::builder()
            .uri("/reviews/123")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(spa.status(), StatusCode::OK);
    let bytes = spa.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&bytes).contains("Admin"));

    let api_missing = send(
        &h.router,
        Request::builder()
            .uri("/api/nope")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(api_missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_body(api_missing).await["error"]["code"],
        ErrorCode::NotFound.code()
    );

    for path in [
        "/../Cargo.toml",
        "/%2e%2e/Cargo.toml",
        "/assets/../../Cargo.toml",
    ] {
        let response = send(
            &h.router,
            Request::builder().uri(path).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

fn authed(method: Method, uri: &str, jar: &CookieJar) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, jar.header())
        .header("x-csrf-token", jar.get("admin_csrf").unwrap_or(""))
        .body(Body::empty())
        .unwrap()
}

fn authed_json(method: Method, uri: &str, jar: &CookieJar, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, jar.header())
        .header("x-csrf-token", jar.get("admin_csrf").unwrap_or(""))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn role_gates_and_review_queue_proxy() {
    let h = harness(10, false).await;
    let admin = login(&h.router, "admin@example.com").await;
    let reviewer = login(&h.router, "reviewer@example.com").await;

    let response = send(
        &h.router,
        authed(Method::GET, "/api/reviews?cursor=abc&limit=7", &reviewer),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["next_cursor"], "next-review");
    assert_eq!(body["transfers"].as_array().unwrap().len(), 1);
    let item = &body["transfers"][0];
    assert_eq!(item["id"], "55555555-5555-4555-8555-555555555555");
    assert_eq!(item["user_id"], "66666666-6666-4666-8666-666666666666");
    assert_eq!(item["amount"], 1500);
    assert_eq!(item["currency"], "USD");
    assert_eq!(item["state"], "in_review");
    assert_eq!(item["risk_reasons"], json!(["high amount"]));
    assert_eq!(item["review_requested_at"], "2023-11-14T22:16:40Z");
    assert_eq!(item["created_at"], "2023-11-14T22:13:20Z");
    assert_eq!(item["updated_at"], "2023-11-14T22:15:00Z");
    {
        let seen = h.fake_transfer.list_seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0].0,
            format!("Bearer {}", reviewer.get("admin_access").unwrap())
        );
        assert_eq!(seen[0].1, "abc");
        assert_eq!(seen[0].2, 7);
    }

    let forbidden_reviews = send(&h.router, authed(Method::GET, "/api/reviews", &admin)).await;
    assert_eq!(forbidden_reviews.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(forbidden_reviews).await["error"]["code"],
        ErrorCode::Forbidden.code()
    );

    let forbidden_users = send(&h.router, authed(Method::GET, "/api/users", &reviewer)).await;
    assert_eq!(forbidden_users.status(), StatusCode::FORBIDDEN);

    let users = send(
        &h.router,
        authed(Method::GET, "/api/users?limit=1&cursor=start", &admin),
    )
    .await;
    assert_eq!(users.status(), StatusCode::OK);
    let body = json_body(users).await;
    assert_eq!(body["next_cursor"], "next-user");
    assert_eq!(body["users"].as_array().unwrap().len(), 1);
    let user = &body["users"][0];
    assert_eq!(user["email"], "alice@example.com");
    assert_eq!(user["roles"], json!(["admin"]));
    assert_eq!(user["created_at"], "2023-11-14T22:13:20Z");
    {
        let seen = h.fake.list_seen.lock().unwrap();
        let last = seen.last().unwrap();
        assert_eq!(
            last.0,
            format!("Bearer {}", admin.get("admin_access").unwrap())
        );
        assert_eq!(last.1, "");
        assert_eq!(last.2, "start");
        assert_eq!(last.3, 1);
    }

    let searched = send(
        &h.router,
        authed(Method::GET, "/api/users?query=ali", &admin),
    )
    .await;
    assert_eq!(searched.status(), StatusCode::OK);
    let body = json_body(searched).await;
    assert_eq!(body["users"].as_array().unwrap().len(), 1);
    assert_eq!(body["users"][0]["email"], "alice@example.com");
    assert_eq!(body["next_cursor"], "");

    let by_role = send(
        &h.router,
        authed(Method::GET, "/api/users?role=reviewer", &admin),
    )
    .await;
    assert_eq!(by_role.status(), StatusCode::OK);
    let body = json_body(by_role).await;
    assert_eq!(body["users"].as_array().unwrap().len(), 1);
    assert_eq!(body["users"][0]["email"], "bob@example.com");
    assert_eq!(
        h.fake.list_roles_seen.lock().unwrap().last().unwrap(),
        "reviewer"
    );

    let bad_role = send(
        &h.router,
        authed(Method::GET, "/api/users?role=bad", &admin),
    )
    .await;
    assert_eq!(bad_role.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = json_body(bad_role).await;
    assert_eq!(body["error"]["code"], ErrorCode::InvalidInput.code());
    assert!(body["error"]["fields"]["role"].is_string());
}

#[tokio::test]
async fn review_actions_forward_note_and_map_errors() {
    let h = harness(10, false).await;
    let reviewer = login(&h.router, "reviewer@example.com").await;

    let approved = send(
        &h.router,
        authed_json(
            Method::POST,
            "/api/reviews/transfer-1/approve",
            &reviewer,
            json!({"note": "called Alice"}),
        ),
    )
    .await;
    assert_eq!(approved.status(), StatusCode::OK);
    let body = json_body(approved).await;
    assert_eq!(body["transfer"]["state"], "funds_held");
    assert_eq!(body["transfer"]["id"], "transfer-1");
    assert_eq!(
        h.fake_transfer.action_seen.lock().unwrap()[0],
        (
            "approve".to_owned(),
            format!("Bearer {}", reviewer.get("admin_access").unwrap()),
            "transfer-1".to_owned(),
            "called Alice".to_owned(),
        )
    );

    let rejected = send(
        &h.router,
        authed_json(
            Method::POST,
            "/api/reviews/transfer-2/reject",
            &reviewer,
            json!({"note": "wrong recipient"}),
        ),
    )
    .await;
    assert_eq!(rejected.status(), StatusCode::OK);
    let body = json_body(rejected).await;
    assert_eq!(body["transfer"]["state"], "compensating");
    assert_eq!(body["transfer"]["failure_reason"], "review_rejected");
    assert_eq!(h.fake_transfer.action_seen.lock().unwrap()[1].0, "reject");

    let empty = send(
        &h.router,
        authed_json(
            Method::POST,
            "/api/reviews/transfer-3/approve",
            &reviewer,
            json!({"note": "  "}),
        ),
    )
    .await;
    assert_eq!(empty.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = json_body(empty).await;
    assert_eq!(body["error"]["code"], ErrorCode::InvalidInput.code());
    assert!(body["error"]["fields"]["note"].is_string());
    assert_eq!(h.fake_transfer.action_seen.lock().unwrap().len(), 2);

    let conflict = send(
        &h.router,
        authed_json(
            Method::POST,
            "/api/reviews/conflict/approve",
            &reviewer,
            json!({"note": "too late"}),
        ),
    )
    .await;
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_body(conflict).await["error"]["code"],
        ErrorCode::Conflict.code()
    );

    let upstream_forbidden = send(
        &h.router,
        authed_json(
            Method::POST,
            "/api/reviews/forbidden/approve",
            &reviewer,
            json!({"note": "not allowed"}),
        ),
    )
    .await;
    assert_eq!(upstream_forbidden.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(upstream_forbidden).await["error"]["code"],
        ErrorCode::Forbidden.code()
    );

    let no_csrf = Request::builder()
        .method(Method::POST)
        .uri("/api/reviews/transfer-4/approve")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, reviewer.header())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"note": "x"}).to_string()))
        .unwrap();
    assert_eq!(
        send(&h.router, no_csrf).await.status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn user_role_updates_validate_forward_and_map_errors() {
    let h = harness(10, false).await;
    let admin = login(&h.router, "admin@example.com").await;

    let updated = send(
        &h.router,
        authed_json(
            Method::PUT,
            "/api/users/user-1/roles",
            &admin,
            json!({"roles": ["reviewer"]}),
        ),
    )
    .await;
    assert_eq!(updated.status(), StatusCode::OK);
    let body = json_body(updated).await;
    assert_eq!(body["user"]["id"], "user-1");
    assert_eq!(body["user"]["roles"], json!(["reviewer"]));
    assert_eq!(body["user"]["created_at"], "2023-11-14T22:13:20Z");
    assert_eq!(
        h.fake.set_seen.lock().unwrap()[0],
        (
            format!("Bearer {}", admin.get("admin_access").unwrap()),
            "user-1".to_owned(),
            vec!["reviewer".to_owned()],
        )
    );

    let bad_roles = send(
        &h.router,
        authed_json(
            Method::PUT,
            "/api/users/user-2/roles",
            &admin,
            json!({"roles": ["bad"]}),
        ),
    )
    .await;
    assert_eq!(bad_roles.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = json_body(bad_roles).await;
    assert_eq!(body["error"]["code"], ErrorCode::InvalidInput.code());
    assert!(body["error"]["fields"]["roles"].is_string());

    let missing = send(
        &h.router,
        authed_json(
            Method::PUT,
            "/api/users/missing/roles",
            &admin,
            json!({"roles": ["reviewer"]}),
        ),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_body(missing).await["error"]["code"],
        ErrorCode::NotFound.code()
    );

    let forbidden = send(
        &h.router,
        authed_json(
            Method::PUT,
            "/api/users/forbidden/roles",
            &admin,
            json!({"roles": ["reviewer"]}),
        ),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    let revoked = send(
        &h.router,
        authed(Method::GET, "/api/users?query=revoked", &admin),
    )
    .await;
    assert_eq!(revoked.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(revoked).await["error"]["code"],
        ErrorCode::Forbidden.code()
    );

    let no_csrf = Request::builder()
        .method(Method::PUT)
        .uri("/api/users/user-3/roles")
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, admin.header())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"roles": ["reviewer"]}).to_string()))
        .unwrap();
    assert_eq!(
        send(&h.router, no_csrf).await.status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn missing_transfer_client_returns_internal_error() {
    let signer = TestSigner::new();
    let web = TestWeb::new();
    let router = admin::new(admin::AdminConfig {
        auth: None,
        transfer: None,
        verifier: Some(signer.verifier()),
        public_origin: ORIGIN.to_owned(),
        cookie_secure: false,
        trust_proxy: false,
        login_limit: 10,
        web_dir: web.dir.clone(),
    });
    let token = signer.issue(Uuid::new_v4(), &["reviewer".to_owned()]);
    let response = send(
        &router,
        Request::builder()
            .uri("/api/reviews")
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, format!("admin_access={token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        json_body(response).await["error"]["code"],
        ErrorCode::Internal.code()
    );
}

#[tokio::test]
async fn readiness_checks_probe_upstream_services() {
    let signer = TestSigner::new();
    let fake = Arc::new(FakeAuth::new(signer));
    let (auth_rpc, auth_client) = start_fake_auth(fake).await;
    let fake_transfer = Arc::new(FakeTransfer::default());
    let (transfer_rpc, transfer_client) = start_fake_transfer(fake_transfer).await;

    let auth_check = admin::health::auth_check(auth_client);
    assert!(auth_check().await.is_ok());
    let transfer_check = admin::health::transfer_check(transfer_client);
    assert!(transfer_check().await.is_ok());

    auth_rpc.stop().await.unwrap();
    transfer_rpc.stop().await.unwrap();
}

#[tokio::test]
async fn refresh_revokes_a_user_whose_roles_were_removed() {
    let h = harness(10, false).await;
    let reviewer = login(&h.router, "reviewer@example.com").await;
    h.fake
        .role_overrides
        .lock()
        .unwrap()
        .insert("reviewer@example.com".to_owned(), Vec::new());

    let response = send(
        &h.router,
        Request::builder()
            .method(Method::POST)
            .uri("/api/session/refresh")
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, reviewer.header())
            .header("x-csrf-token", reviewer.get("admin_csrf").unwrap())
            .body(Body::empty())
            .unwrap(),
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(response).await["error"]["code"],
        ErrorCode::Forbidden.code()
    );
    let logged_out = h.fake.logged_out.lock().unwrap().clone();
    assert_eq!(logged_out.len(), 1);
    assert!(logged_out[0].starts_with("refresh-"));
}

#[tokio::test]
async fn api_errors_are_never_cached() {
    let h = harness(10, false).await;

    let unauthorized = send(
        &h.router,
        Request::builder()
            .uri("/api/session")
            .header(header::ORIGIN, ORIGIN)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauthorized.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    let missing = send(
        &h.router,
        Request::builder()
            .uri("/api/nope")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        missing.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    let wrong_origin = Request::builder()
        .method(Method::POST)
        .uri("/api/session")
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(request_body()))
        .unwrap();
    let forbidden = send(&h.router, wrong_origin).await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        forbidden.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
}

#[tokio::test]
async fn review_detail_requires_reviewer_and_returns_history() {
    let h = harness(10, false).await;
    let admin = login(&h.router, "admin@example.com").await;
    let reviewer = login(&h.router, "reviewer@example.com").await;

    let denied = send(
        &h.router,
        authed(
            Method::GET,
            "/api/reviews/55555555-5555-4555-8555-555555555555",
            &admin,
        ),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(h.fake_transfer.detail_seen.lock().unwrap().is_empty());

    let response = send(
        &h.router,
        authed(
            Method::GET,
            "/api/reviews/55555555-5555-4555-8555-555555555555",
            &reviewer,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["id"], "55555555-5555-4555-8555-555555555555");
    assert_eq!(body["user_id"], "66666666-6666-4666-8666-666666666666");
    assert_eq!(body["state"], "in_review");
    assert_eq!(body["risk_reasons"], json!(["high amount"]));
    assert_eq!(body["review_requested_at"], "2023-11-14T22:16:40Z");
    assert_eq!(body["risk_decisions"].as_array().unwrap().len(), 2);
    assert_eq!(body["risk_decisions"][0]["decision"], "review");
    assert_eq!(body["risk_decisions"][0]["decided_by"], "risk engine");
    assert_eq!(body["risk_decisions"][1]["decision"], "approve");
    assert_eq!(body["risk_decisions"][1]["note"], "called Alice");
    assert_eq!(body["steps"][0]["step"], "hold");
    assert_eq!(body["steps"][0]["outcome"], "succeeded");
    {
        let seen = h.fake_transfer.detail_seen.lock().unwrap();
        assert_eq!(
            seen[0],
            (
                format!("Bearer {}", reviewer.get("admin_access").unwrap()),
                "55555555-5555-4555-8555-555555555555".to_owned(),
            )
        );
    }

    let missing = send(
        &h.router,
        authed(Method::GET, "/api/reviews/missing", &reviewer),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        json_body(missing).await["error"]["code"],
        ErrorCode::NotFound.code()
    );

    let forbidden = send(
        &h.router,
        authed(Method::GET, "/api/reviews/forbidden", &reviewer),
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn audit_log_requires_admin_and_forwards_source() {
    let h = harness(10, false).await;
    let admin = login(&h.router, "admin@example.com").await;
    let reviewer = login(&h.router, "reviewer@example.com").await;

    let denied = send(&h.router, authed(Method::GET, "/api/audit", &reviewer)).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let users = send(
        &h.router,
        authed(
            Method::GET,
            "/api/audit?source=auth&query=roles&limit=5&cursor=abc",
            &admin,
        ),
    )
    .await;
    assert_eq!(users.status(), StatusCode::OK);
    let body = json_body(users).await;
    assert_eq!(body["next_cursor"], "next-auth-audit");
    let entry = &body["entries"][0];
    assert_eq!(entry["id"], "7");
    assert_eq!(entry["at"], "2023-11-14T22:16:40Z");
    assert_eq!(entry["actor"], "admin-1");
    assert_eq!(entry["action"], "user.roles.set");
    assert_eq!(entry["target"], "user-2");
    assert_eq!(entry["details"]["after"], json!(["admin", "reviewer"]));
    assert_eq!(entry["client"], "admin");
    assert_eq!(entry["request_id"], "req-audit");
    assert_eq!(entry["trace_id"], "trace-audit");
    {
        let seen = h.fake.audit_seen.lock().unwrap();
        assert_eq!(
            seen[0],
            (
                format!("Bearer {}", admin.get("admin_access").unwrap()),
                "roles".to_owned(),
                "abc".to_owned(),
                5,
            )
        );
    }

    let transfers = send(
        &h.router,
        authed(Method::GET, "/api/audit?source=transfer&limit=1", &admin),
    )
    .await;
    assert_eq!(transfers.status(), StatusCode::OK);
    let body = json_body(transfers).await;
    assert_eq!(body["next_cursor"], "next-transfer-audit");
    assert_eq!(body["entries"][0]["id"], "9");
    assert_eq!(body["entries"][0]["action"], "transfer.approve");
    assert_eq!(body["entries"][0]["details"]["note"], "called Alice");
    {
        let seen = h.fake_transfer.audit_seen.lock().unwrap();
        assert_eq!(
            seen[0],
            (
                format!("Bearer {}", admin.get("admin_access").unwrap()),
                String::new(),
                String::new(),
                1,
            )
        );
    }

    let bad_source = send(
        &h.router,
        authed(Method::GET, "/api/audit?source=wallet", &admin),
    )
    .await;
    assert_eq!(bad_source.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = json_body(bad_source).await;
    assert_eq!(body["error"]["code"], ErrorCode::InvalidInput.code());
    assert!(body["error"]["fields"]["source"].is_string());

    let upstream_forbidden = send(
        &h.router,
        authed(Method::GET, "/api/audit?query=forbidden", &admin),
    )
    .await;
    assert_eq!(upstream_forbidden.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(upstream_forbidden).await["error"]["code"],
        ErrorCode::Forbidden.code()
    );

    let no_store = send(&h.router, authed(Method::GET, "/api/audit", &admin)).await;
    assert_eq!(no_store.status(), StatusCode::OK);
    assert_eq!(
        no_store.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
}

#[tokio::test]
async fn transfer_history_requires_reviewer_and_forwards_filters() {
    let h = harness(10, false).await;
    let admin = login(&h.router, "admin@example.com").await;
    let reviewer = login(&h.router, "reviewer@example.com").await;

    let denied = send(
        &h.router,
        authed(Method::GET, "/api/transfers?state=completed", &admin),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(h.fake_transfer.history_seen.lock().unwrap().is_empty());

    let response = send(
        &h.router,
        authed(
            Method::GET,
            "/api/transfers?state=completed&user_id=66666666-6666-4666-8666-666666666666&cursor=abc&limit=5",
            &reviewer,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["next_cursor"], "next-history");
    assert_eq!(body["transfers"].as_array().unwrap().len(), 1);
    let item = &body["transfers"][0];
    assert_eq!(item["id"], "77777777-7777-4777-8777-777777777777");
    assert_eq!(item["user_id"], "66666666-6666-4666-8666-666666666666");
    assert_eq!(item["state"], "completed");
    assert_eq!(item["risk_reasons"], json!(["manual review"]));
    assert_eq!(item["review_requested_at"], "2023-11-14T22:20:00Z");
    {
        let seen = h.fake_transfer.history_seen.lock().unwrap();
        assert_eq!(
            seen[0],
            (
                format!("Bearer {}", reviewer.get("admin_access").unwrap()),
                "completed".to_owned(),
                "66666666-6666-4666-8666-666666666666".to_owned(),
                "abc".to_owned(),
                5,
            )
        );
    }

    let bad_state = send(
        &h.router,
        authed(Method::GET, "/api/transfers?state=bad", &reviewer),
    )
    .await;
    assert_eq!(bad_state.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = json_body(bad_state).await;
    assert_eq!(body["error"]["code"], ErrorCode::InvalidInput.code());
    assert!(body["error"]["fields"]["state"].is_string());

    let bad_user = send(
        &h.router,
        authed(Method::GET, "/api/transfers?user_id=bad", &reviewer),
    )
    .await;
    assert_eq!(bad_user.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(json_body(bad_user).await["error"]["fields"]["user_id"].is_string());
}

#[tokio::test]
async fn audit_log_forwards_action_and_time_filters() {
    let h = harness(10, false).await;
    let admin = login(&h.router, "admin@example.com").await;

    let response = send(
        &h.router,
        authed(
            Method::GET,
            "/api/audit?source=transfer&action=transfer.approve&from=2023-11-14T22:13:20Z&to=2023-11-14T22:16:40Z",
            &admin,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    {
        let seen = h.fake_transfer.audit_filters_seen.lock().unwrap();
        assert_eq!(
            seen[0],
            AuditFilterCall {
                action: "transfer.approve".to_owned(),
                from: Some(1_700_000_000),
                to: Some(1_700_000_200),
            }
        );
    }

    let auth_response = send(
        &h.router,
        authed(
            Method::GET,
            "/api/audit?source=auth&action=user.roles.set&from=2023-11-14T22:13:20Z&to=2023-11-14T22:16:40Z",
            &admin,
        ),
    )
    .await;
    assert_eq!(auth_response.status(), StatusCode::OK);
    {
        let seen = h.fake.audit_filters_seen.lock().unwrap();
        assert_eq!(
            seen[0],
            AuditFilterCall {
                action: "user.roles.set".to_owned(),
                from: Some(1_700_000_000),
                to: Some(1_700_000_200),
            }
        );
    }

    let bad_from = send(
        &h.router,
        authed(Method::GET, "/api/audit?from=not-a-time", &admin),
    )
    .await;
    assert_eq!(bad_from.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = json_body(bad_from).await;
    assert_eq!(body["error"]["code"], ErrorCode::InvalidInput.code());
    assert!(body["error"]["fields"]["from"].is_string());

    let bad_to = send(
        &h.router,
        authed(Method::GET, "/api/audit?to=2023-11-14", &admin),
    )
    .await;
    assert_eq!(bad_to.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(json_body(bad_to).await["error"]["fields"]["to"].is_string());
}
