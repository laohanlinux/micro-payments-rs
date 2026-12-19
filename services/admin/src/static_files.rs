//! Serves the built React frontend and its SPA fallback.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode, header},
    response::Response,
};
use payments_shared::platform::{errors::AppError, http::error_response};

use crate::app::AppState;

pub async fn serve(State(state): State<AppState>, request: Request) -> Response {
    if request.method() != Method::GET {
        return error_response(&AppError::not_found().context("route"), None);
    }
    let path = request.uri().path();
    if !safe_path(path) {
        return error_response(&AppError::not_found().context("asset"), None);
    }
    let relative = path.trim_start_matches('/');
    if !relative.is_empty() {
        if let Ok(bytes) = tokio::fs::read(state.config.web_dir.join(relative)).await {
            return file_response(relative, bytes);
        }
        if relative.starts_with("assets/")
            || relative
                .rsplit('/')
                .next()
                .is_some_and(|name| name.contains('.'))
        {
            return error_response(&AppError::not_found().context("asset"), None);
        }
    }
    match tokio::fs::read(state.config.web_dir.join("index.html")).await {
        Ok(bytes) => html_response(bytes),
        Err(error) => error_response(
            &AppError::internal(error).context("read admin index.html"),
            None,
        ),
    }
}

fn safe_path(path: &str) -> bool {
    !path.contains('%')
        && !path.contains('\\')
        && !path.contains('\0')
        && !path
            .split('/')
            .any(|segment| segment == "." || segment == "..")
}

fn html_response(bytes: Vec<u8>) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .expect("a valid HTML response")
}

fn file_response(relative: &str, bytes: Vec<u8>) -> Response {
    let content_type = match relative.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    let cache = if relative.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else if relative == "index.html" {
        "no-store"
    } else {
        "no-cache"
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, cache)
        .body(Body::from(bytes))
        .expect("a valid static response")
}
