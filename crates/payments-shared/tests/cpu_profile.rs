//! Coverage for the pprof-compatible CPU profile endpoint.

use std::{
    io::Read as _,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt as _;
use payments_shared::platform::{ErrorCode, debug, profiling};
use pprof::protos::Message as _;
use tower::ServiceExt as _;

#[tokio::test]
async fn cpu_profile_returns_gzipped_pprof_samples() {
    let stop = Arc::new(AtomicBool::new(false));
    let burn = std::thread::spawn({
        let stop = stop.clone();
        move || {
            let mut value = 0_u64;
            while !stop.load(Ordering::Relaxed) {
                value =
                    std::hint::black_box(value.wrapping_mul(6364136223846793005).wrapping_add(1));
            }
            value
        }
    });

    let app = debug::router("wallet", "1.2.3");
    let response = app
        .oneshot(
            Request::get("/internal/debug/pprof/profile?seconds=1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    stop.store(true, Ordering::Relaxed);
    let _ = burn.join();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "application/octet-stream"
    );
    assert!(
        response
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("profile")
    );
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(&body[..])
        .read_to_end(&mut decoded)
        .unwrap();
    let profile = pprof::protos::Profile::decode(decoded.as_slice()).unwrap();
    assert!(!profile.sample.is_empty(), "profile should contain samples");
    assert!(!profile.string_table.is_empty());
    assert!(profile.string_table.iter().any(|value| value == "cpu"));

    // Only one CPU profile can run at a time.
    let first = tokio::spawn(profiling::cpu_profile(1));
    tokio::time::sleep(Duration::from_millis(150)).await;
    let conflict = profiling::cpu_profile(1).await.unwrap_err();
    assert_eq!(conflict.status(), 409);
    assert_eq!(conflict.code(), ErrorCode::Conflict.code());
    assert!(!first.await.unwrap().unwrap().is_empty());
}
