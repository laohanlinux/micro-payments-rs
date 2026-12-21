//! Access-token verification and shared HTTP plumbing.

mod common;
use common::Signer;

use std::time::Duration;

use axum::response::Response;
use base64::Engine as _;
use chrono::Utc;
use http::{StatusCode, header::CONTENT_TYPE};
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use payments_shared::platform::{
    AppError, ErrorCode,
    authn::{self, Role, Verifier},
    http::{self as api, decode_json, error_response, json_response, query_int},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

fn key_der(seed: u8) -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend(std::iter::repeat_n(seed, 32));
    der
}

fn key_pem(seed: u8) -> Vec<u8> {
    let body = base64::engine::general_purpose::STANDARD.encode(key_der(seed));
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n").into_bytes()
}

fn public_pem(public_key: &[u8]) -> Vec<u8> {
    let mut der = vec![
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    der.extend_from_slice(public_key);
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN PUBLIC KEY-----\n{body}\n-----END PUBLIC KEY-----\n").into_bytes()
}

fn signer(seed: u8) -> Signer {
    Signer::from_pem(&key_pem(seed), Duration::from_secs(15 * 60)).unwrap()
}

fn verifier() -> Verifier {
    let signer = signer(7);
    Verifier::from_pem(&public_pem(signer.public_key())).unwrap()
}

#[derive(Clone, Serialize)]
struct Claims<'a> {
    iss: &'a str,
    sub: String,
    aud: Vec<&'a str>,
    iat: i64,
    exp: Option<i64>,
    jti: String,
}

fn forge(seed: u8, header: &Header, claims: &Claims<'_>) -> String {
    let key = EncodingKey::from_ed_der(&key_der(seed));
    encode(header, claims, &key).unwrap()
}

#[test]
fn role_vocabulary_is_stable_and_ordered() {
    assert_eq!(Role::ALL, [Role::Admin, Role::Reviewer]);
    assert_eq!(Role::Admin.as_str(), "admin");
    assert_eq!(Role::Reviewer.as_str(), "reviewer");
    assert_eq!(Role::parse("admin"), Some(Role::Admin));
    assert_eq!(Role::parse("reviewer"), Some(Role::Reviewer));
    assert_eq!(Role::parse("ops"), None);
    assert!(Role::Admin < Role::Reviewer);
    let user = authn::User {
        id: Uuid::new_v4(),
        roles: vec!["reviewer".to_owned()],
    };
    assert!(user.has_role(Role::Reviewer));
    assert!(!user.has_role(Role::Admin));
}

#[test]
fn public_key_pem_and_key_id_roundtrip() {
    let signer = signer(7);
    let verifier = verifier();
    assert_eq!(verifier.key_id(), signer.key_id());
    assert_eq!(verifier.key_id(), authn::key_id(signer.public_key()));
    assert_eq!(verifier.key_id().len(), 11);
    assert!(authn::read_public_key(&public_pem(signer.public_key())).is_ok());
    assert!(Verifier::from_public_key(&[0_u8; 31]).is_err());
}

#[test]
fn valid_tokens_identify_the_user_and_roles() {
    let signer = signer(7);
    let user = Uuid::new_v4();
    let token = signer
        .issue(user, Utc::now(), &["reviewer".to_owned(), "ops".to_owned()])
        .unwrap();

    let verified = verifier().verify(&token).expect("a valid token");
    assert_eq!(verified.id, user);
    assert_eq!(verified.roles, ["reviewer", "ops"]);
}

#[test]
fn invalid_tokens_are_unauthenticated() {
    let signer = signer(7);
    let verifier = verifier();
    let user = Uuid::new_v4();
    let now = Utc::now();
    let valid = signer.issue(user, now, &[]).unwrap();
    let other = signer.issue(Uuid::new_v4(), now, &[]).unwrap();

    let mut header = Header::new(Algorithm::EdDSA);
    header.kid = Some(verifier.key_id().to_owned());

    let base = Claims {
        iss: authn::ISSUER,
        sub: user.to_string(),
        aud: vec![authn::AUDIENCE],
        iat: now.timestamp(),
        exp: Some((now + chrono::Duration::minutes(1)).timestamp()),
        jti: Uuid::new_v4().to_string(),
    };

    let expired = {
        let mut claims = base.clone();
        claims.exp = Some((now - chrono::Duration::minutes(1)).timestamp());
        forge(7, &header, &claims)
    };

    let other_key = forge(9, &header, &base);

    let wrong_audience = {
        let mut claims = base.clone();
        claims.aud = vec!["someone-else"];
        forge(7, &header, &claims)
    };

    let no_expiry = {
        let mut claims = base.clone();
        claims.exp = None;
        forge(7, &header, &claims)
    };

    let unknown_kid = {
        let mut header = header.clone();
        header.kid = Some("unknown".to_owned());
        forge(7, &header, &base)
    };

    let no_kid = {
        let mut header = header.clone();
        header.kid = None;
        forge(7, &header, &base)
    };

    let other_parts: Vec<&str> = other.split('.').collect();
    let valid_parts: Vec<&str> = valid.split('.').collect();
    let swapped = format!("{}.{}.{}", other_parts[0], other_parts[1], valid_parts[2]);

    let hs256 = {
        let key = EncodingKey::from_secret(signer.public_key()).unwrap();
        let mut hs_header = Header::new(Algorithm::HS256);
        hs_header.kid = header.kid.clone();
        encode(&hs_header, &base, &key).unwrap()
    };

    let alg_none = {
        let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::json!({"alg": "none", "kid": verifier.key_id()}).to_string());
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_string(&base).unwrap());
        format!("{header}.{payload}.")
    };

    let cases = [
        ("expired", expired),
        ("another key", other_key),
        ("wrong audience", wrong_audience),
        ("no expiry", no_expiry),
        ("alg none", alg_none),
        ("HS256 with the public key as secret", hs256),
        ("unknown key ID", unknown_kid),
        ("missing key ID", no_kid),
        ("swapped claims", swapped),
        ("not a JWT", "hello".to_owned()),
    ];

    for (name, token) in cases {
        let error = verifier.verify(&token).expect_err(name);
        assert_eq!(error.status(), 401, "{name}");
        assert_eq!(error.code(), ErrorCode::Unauthenticated.code(), "{name}");
        assert_eq!(
            error.message(),
            "unauthenticated: invalid or expired access token",
            "{name}"
        );
    }
}

#[test]
fn missing_tokens_say_so() {
    let error = authn::missing_token();
    assert_eq!(error.status(), 401);
    assert_eq!(error.code(), ErrorCode::Unauthenticated.code());
    assert_eq!(error.message(), "unauthenticated: missing bearer token");
}

#[test]
fn bearer_parsing_matches_go() {
    assert_eq!(authn::bearer("Bearer abc.def"), "abc.def");
    assert_eq!(authn::bearer("bearer abc"), "abc");
    assert_eq!(authn::bearer("Basic abc"), "");
    assert_eq!(authn::bearer("Bearer"), "");
    assert_eq!(authn::bearer(""), "");
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Payload {
    name: String,
    count: i32,
}

#[test]
fn decode_json_is_strict() {
    let value: Payload = decode_json(br#"{"name":"alice","count":2}"#).unwrap();
    assert_eq!(
        value,
        Payload {
            name: "alice".to_owned(),
            count: 2
        }
    );

    let cases = [
        ("", 400, ErrorCode::BadRequest),
        ("{", 400, ErrorCode::BadRequest),
        (
            r#"{"name":"alice","count":2} trailing"#,
            400,
            ErrorCode::BadRequest,
        ),
        (
            r#"{"name":"alice","count":2,"extra":true}"#,
            400,
            ErrorCode::BadRequest,
        ),
        (r#"{"name":7,"count":2}"#, 400, ErrorCode::BadRequest),
    ];
    for (body, status, code) in cases {
        let error = decode_json::<Payload>(body.as_bytes()).expect_err(body);
        assert_eq!(error.status(), status, "{body}");
        assert_eq!(error.code(), code.code(), "{body}");
    }

    let oversized = vec![b' '; api::MAX_BODY_BYTES + 1];
    let error = decode_json::<Payload>(&oversized).unwrap_err();
    assert_eq!(error.status(), 413);
    assert_eq!(error.code(), ErrorCode::BodyTooLarge.code());
}

async fn read_error(response: Response) -> (StatusCode, String, serde_json::Value) {
    let status = response.status();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .expect("Content-Type")
        .to_str()
        .unwrap()
        .to_owned();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).expect("a JSON body");
    (status, content_type, value)
}

#[tokio::test]
async fn errors_map_to_the_go_http_contract() {
    let mut invalid = payments_shared::platform::Validation::new();
    invalid.add("amount", "must be positive");
    let invalid = invalid.finish().expect("a validation error");

    let cases = vec![
        (
            AppError::not_found().context("account 42"),
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            "account 42: not found",
        ),
        (
            AppError::conflict().context("wallet exists"),
            StatusCode::CONFLICT,
            ErrorCode::Conflict,
            "wallet exists: conflict",
        ),
        (
            AppError::unauthenticated().detail("bad token"),
            StatusCode::UNAUTHORIZED,
            ErrorCode::Unauthenticated,
            "unauthenticated: bad token",
        ),
        (
            invalid,
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::InvalidInput,
            "invalid input: amount",
        ),
        (
            AppError::new(ErrorCode::InsufficientFunds, "insufficient funds").context("wallet 42"),
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::InsufficientFunds,
            "wallet 42: insufficient funds",
        ),
        (
            AppError::internal(std::io::Error::other("boom")),
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            "internal server error",
        ),
    ];

    for (error, status, code, message) in cases {
        let (got_status, content_type, body) = read_error(error_response(&error, None)).await;
        assert_eq!(got_status, status, "{code:?}");
        assert_eq!(content_type, "application/json", "{code:?}");
        assert_eq!(body["error"]["code"], code.code());
        assert_eq!(body["error"]["message"], message);
        assert!(body["error"].get("request_id").is_none());
        assert!(body["error"].get("fields").is_none() || code == ErrorCode::InvalidInput);
    }
}

#[tokio::test]
async fn responses_are_newline_terminated_json() {
    let response = json_response(StatusCode::OK, &serde_json::json!({"ok": true}));
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(CONTENT_TYPE).unwrap(),
        "application/json"
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&bytes[..], b"{\"ok\":true}\n");
}

#[test]
fn query_int_and_request_id_helpers_match_go() {
    assert_eq!(query_int(None, "limit", 20).unwrap(), 20);
    assert_eq!(query_int(Some(""), "limit", 20).unwrap(), 20);
    assert_eq!(query_int(Some("50"), "limit", 20).unwrap(), 50);
    let error = query_int(Some("many"), "limit", 20).unwrap_err();
    assert_eq!(error.status(), 422);
    assert_eq!(error.fields().unwrap()["limit"], "must be a whole number");

    let id = api::generate_request_id();
    assert_eq!(id.len(), 32);
    assert!(api::valid_request_id(&id));
    assert!(!api::valid_request_id(""));
    assert!(!api::valid_request_id(&"a".repeat(65)));
    assert!(!api::valid_request_id("bad id"));
}
