use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use payments_shared::platform::{
    AppError, Env, MAX_ATTEMPTS, Retryable,
    config::{InvalidValue, parse_bool, parse_duration},
    connect, retry, rpc,
};
use payments_shared::proto::generated::auth::v1::MeResponse;

#[test]
fn env_collects_every_problem() {
    let vars = BTreeMap::from([("PORT", "eighty"), ("MODE", "fast"), ("NAME", "  ")]);
    let mut env = Env::new(|key: &str| vars.get(key).map(|value| (*value).to_owned()));

    assert_eq!(env.int("PORT", 8080), 8080);
    assert_eq!(env.one_of("MODE", "safe", &["safe", "strict"]), "fast");
    assert_eq!(env.required("NAME"), "");
    assert_eq!(
        env.duration("TIMEOUT", Duration::from_secs(5)),
        Duration::from_secs(5)
    );

    let error = env.error().expect("invalid configuration");
    assert_eq!(error.problems().len(), 3);
    let text = error.to_string();
    assert!(text.starts_with("invalid configuration:\n  "));
    for key in ["PORT:", "MODE:", "NAME:"] {
        assert!(text.contains(key), "missing {key} in:\n{text}");
    }
    assert!(env.finish().is_err());
}

#[test]
fn env_reads_typed_values_and_parses_custom_types() {
    let vars = BTreeMap::from([
        ("HOST", "  postgres.internal  "),
        ("EMPTY", "   "),
        ("PORT", "5432"),
        ("ENABLED", "TRUE"),
        ("TIMEOUT", "1m30s"),
        ("MODE", "strict"),
        ("BAD_CUSTOM", "nope"),
    ]);
    let mut env = Env::new(|key: &str| vars.get(key).map(|value| (*value).to_owned()));

    assert_eq!(env.string("HOST", "localhost"), "postgres.internal");
    assert_eq!(env.string("EMPTY", "fallback"), "fallback");
    assert_eq!(env.required("HOST"), "postgres.internal");
    assert_eq!(env.int("PORT", 8080), 5432);
    assert!(env.bool("ENABLED", false));
    assert_eq!(
        env.duration("TIMEOUT", Duration::from_secs(5)),
        Duration::from_secs(90)
    );
    assert_eq!(env.one_of("MODE", "safe", &["safe", "strict"]), "strict");

    let custom = env.parse("BAD_CUSTOM", 7_u64, |value| {
        value.parse::<u64>().map_err(|_| InvalidValue)
    });
    assert_eq!(custom, 7);
    let error = env.error().expect("one invalid custom value");
    assert_eq!(error.problems().len(), 1);
    assert!(error.problems()[0].contains("BAD_CUSTOM"));

    let clean = Env::new(|_key: &str| None);
    assert!(clean.finish().is_ok());
}

#[test]
fn parse_bool_matches_go_forms() {
    for value in ["1", "t", "T", "TRUE", "true", "True"] {
        assert_eq!(parse_bool(value), Ok(true), "{value}");
    }
    for value in ["0", "f", "F", "FALSE", "false", "False"] {
        assert_eq!(parse_bool(value), Ok(false), "{value}");
    }
    for value in ["", "yes", "no", "2", "true "] {
        assert_eq!(parse_bool(value), Err(InvalidValue), "{value:?}");
    }
}

#[test]
fn parse_duration_accepts_go_forms_and_rejects_invalid_values() {
    let cases = [
        ("0", Duration::ZERO),
        ("5s", Duration::from_secs(5)),
        ("1m30s", Duration::from_secs(90)),
        ("1.5h", Duration::from_secs(5_400)),
        ("250ms", Duration::from_millis(250)),
        ("500us", Duration::from_micros(500)),
        ("500µs", Duration::from_micros(500)),
        ("500μs", Duration::from_micros(500)),
        ("100ns", Duration::from_nanos(100)),
        ("+2s", Duration::from_secs(2)),
    ];
    for (value, expected) in cases {
        assert_eq!(parse_duration(value), Ok(expected), "{value}");
    }

    for value in ["", "5", "1x", "-1s", "s", ".5s", "1..5s", "1.2.3s"] {
        assert_eq!(parse_duration(value), Err(InvalidValue), "{value:?}");
    }
}

#[derive(Debug, Clone, Copy)]
struct TestError {
    retryable: bool,
}

impl Retryable for TestError {
    fn retryable(&self) -> bool {
        self.retryable
    }
}

#[tokio::test]
async fn retry_retries_only_retryable_errors() {
    let calls = Arc::new(AtomicUsize::new(0));
    let operation_calls = Arc::clone(&calls);
    let result = retry(move || {
        let calls = Arc::clone(&operation_calls);
        async move {
            let attempt = calls.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt < 2 {
                Err(TestError { retryable: true })
            } else {
                Ok(42)
            }
        }
    })
    .await;
    assert_eq!(result.ok(), Some(42));
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let calls = Arc::new(AtomicUsize::new(0));
    let operation_calls = Arc::clone(&calls);
    let result: Result<(), TestError> = retry(move || {
        let calls = Arc::clone(&operation_calls);
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(TestError { retryable: false })
        }
    })
    .await;
    assert!(matches!(result, Err(TestError { retryable: false })));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let calls = Arc::new(AtomicUsize::new(0));
    let operation_calls = Arc::clone(&calls);
    let result: Result<(), TestError> = retry(move || {
        let calls = Arc::clone(&operation_calls);
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(TestError { retryable: true })
        }
    })
    .await;
    assert!(matches!(result, Err(TestError { retryable: true })));
    assert_eq!(calls.load(Ordering::SeqCst), MAX_ATTEMPTS as usize);
}

#[derive(Debug)]
struct DbError {
    code: &'static str,
}

impl std::fmt::Display for DbError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("database error")
    }
}

impl std::error::Error for DbError {}

impl sqlx::error::DatabaseError for DbError {
    fn message(&self) -> &str {
        "database error"
    }

    fn code(&self) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(self.code))
    }

    fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        self
    }

    fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
        self
    }

    fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
        self
    }

    fn kind(&self) -> sqlx::error::ErrorKind {
        sqlx::error::ErrorKind::Other
    }
}

#[test]
fn postgres_retry_classification_handles_sqlstate_and_wrapped_app_errors() {
    let serialization = sqlx::Error::Database(Box::new(DbError { code: "40001" }));
    let deadlock = sqlx::Error::Database(Box::new(DbError { code: "40P01" }));
    let unique = sqlx::Error::Database(Box::new(DbError { code: "23505" }));
    assert!(serialization.retryable());
    assert!(deadlock.retryable());
    assert!(!unique.retryable());
    assert!(!sqlx::Error::RowNotFound.retryable());

    assert!(AppError::internal(serialization).retryable());
    assert!(!AppError::internal(unique).retryable());
    assert!(!AppError::not_found().retryable());
}

#[test]
fn app_errors_map_status_codes_messages_and_micro_envelopes() {
    let not_found = AppError::not_found();
    assert_eq!(not_found.status(), 404);
    assert_eq!(not_found.code(), "not_found");
    assert_eq!(not_found.client_message(), "not found");

    let mut validation = payments_shared::platform::Validation::new();
    validation.add("b", "must be present");
    validation.add("a", "must be positive");
    let validation_error = validation.finish().expect("validation error");
    assert_eq!(validation_error.status(), 422);
    assert_eq!(validation_error.code(), "invalid_input");
    assert_eq!(validation_error.message(), "invalid input: a, b");
    assert_eq!(validation_error.fields().map(BTreeMap::len), Some(2));
    let micro = validation_error.to_micro_error("payments");
    assert_eq!(micro.id, "payments");
    assert_eq!(micro.code, 422);
    assert_eq!(micro.status, "Unprocessable Entity");
    assert_eq!(micro.detail, "invalid input: a, b");

    let rule = AppError::rule("insufficient_funds", "wallet has too little money");
    assert_eq!(rule.status(), 422);
    assert_eq!(rule.code(), "insufficient_funds");

    let request = AppError::request("rate_limited", "slow down").detail("retry in 1s");
    assert_eq!(request.status(), 429);
    assert_eq!(request.code(), "rate_limited");
    assert_eq!(request.message(), "slow down: retry in 1s");

    let internal = AppError::internal(std::io::Error::other("secret detail")).context("postgres");
    assert!(internal.is_internal());
    assert_eq!(internal.status(), 500);
    assert_eq!(internal.code(), "internal");
    assert_eq!(internal.client_message(), "internal server error");
    assert!(std::error::Error::source(&internal).is_some());
    let micro = internal.to_micro_error("payments");
    assert_eq!(micro.code, 500);
    assert_eq!(micro.detail, "internal server error");
    assert_eq!(micro.status, "Internal Server Error");
}

#[test]
fn rpc_results_round_trip_and_keep_fields() {
    let mut fields = BTreeMap::new();
    fields.insert("amount".to_owned(), "must be positive".to_owned());
    let response = rpc::finish::<MeResponse>(Err(AppError::validation(fields)), "auth")
        .expect("expected errors travel in the response");
    let error = rpc::check(Ok::<_, rust_micro::Error>(response)).unwrap_err();
    assert_eq!(error.status(), 422);
    assert_eq!(error.code(), "invalid_input");
    assert_eq!(error.fields().unwrap()["amount"], "must be positive");

    let internal = rpc::finish::<MeResponse>(
        Err(AppError::internal(std::io::Error::other("secret"))),
        "auth",
    )
    .unwrap_err();
    assert_eq!(internal.code, 500);
    assert_eq!(internal.detail, "internal server error");
}

#[test]
fn rpc_result_rejects_unknown_and_server_codes() {
    for code in ["", "unknown", "internal", "upstream_timeout"] {
        let response = MeResponse {
            user: None,
            result: Some(rpc::RpcResult {
                err_code: code.to_owned(),
                message: "bad".to_owned(),
                fields: Default::default(),
            }),
        };
        let error = rpc::check(Ok::<_, rust_micro::Error>(response)).unwrap_err();
        assert_eq!(error.status(), 500, "{code:?}");
        assert_eq!(error.code(), "internal", "{code:?}");
    }
}

#[test]
fn every_registered_rpc_code_has_one_status() {
    let cases = [
        ("bad_request", 400),
        ("idempotency_key_required", 400),
        ("unauthenticated", 401),
        ("forbidden", 403),
        ("not_found", 404),
        ("conflict", 409),
        ("request_in_progress", 409),
        ("body_too_large", 413),
        ("invalid_input", 422),
        ("failed_precondition", 422),
        ("idempotency_key_reused", 422),
        ("insufficient_funds", 422),
        ("wallet_frozen", 422),
        ("hold_settled", 422),
        ("currency_mismatch", 422),
        ("wallet_required", 422),
        ("quote_expired", 422),
        ("quote_used", 422),
        ("stale", 422),
        ("rejected", 422),
        ("permanent", 422),
        ("undecodable", 422),
        ("webhook", 422),
        ("rate_limited", 429),
        ("upstream_unavailable", 502),
        ("transient", 503),
        ("unavailable", 503),
        ("upstream_timeout", 504),
    ];
    for (code, status) in cases {
        assert_eq!(
            payments_shared::platform::errors::status_for_code(code),
            Some(status),
            "{code}"
        );
    }
}

#[tokio::test]
async fn connect_rejects_invalid_configuration_before_dialing() {
    let error = connect("postgres://localhost/test", 0)
        .await
        .expect_err("zero connections");
    assert!(error.to_string().contains("at least 1"));

    let error = connect("not-a-valid-dsn", 4)
        .await
        .expect_err("invalid dsn");
    let _ = error.to_string();
}
