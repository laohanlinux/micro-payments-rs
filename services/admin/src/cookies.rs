//! Browser cookies for the admin session.

use std::collections::HashMap;

use axum::{
    http::{HeaderMap, HeaderValue, header},
    response::Response,
};

pub const ACCESS_COOKIE: &str = "admin_access";
pub const REFRESH_COOKIE: &str = "admin_refresh";
pub const CSRF_COOKIE: &str = "admin_csrf";
pub const CSRF_HEADER: &str = "x-csrf-token";
pub const ACCESS_PATH: &str = "/";
pub const REFRESH_PATH: &str = "/api/session";
pub const CSRF_PATH: &str = "/";

pub fn parse(headers: &HeaderMap) -> HashMap<String, String> {
    let mut cookies = HashMap::new();
    let Some(header) = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
    else {
        return cookies;
    };
    for pair in header.split(';') {
        let pair = pair.trim();
        if let Some((name, value)) = pair.split_once('=') {
            cookies.insert(name.trim().to_owned(), value.trim().to_owned());
        }
    }
    cookies
}

pub fn get(headers: &HeaderMap, name: &str) -> Option<String> {
    parse(headers)
        .get(name)
        .cloned()
        .filter(|value| !value.is_empty())
}

fn cookie_string(
    name: &str,
    value: &str,
    path: &str,
    http_only: bool,
    secure: bool,
    max_age_zero: bool,
) -> String {
    let mut cookie = format!("{name}={value}; Path={path}; SameSite=Strict");
    if http_only {
        cookie.push_str("; HttpOnly");
    }
    if secure {
        cookie.push_str("; Secure");
    }
    if max_age_zero {
        cookie.push_str("; Max-Age=0");
    }
    cookie
}

pub fn set(name: &str, value: &str, path: &str, http_only: bool, secure: bool) -> String {
    cookie_string(name, value, path, http_only, secure, false)
}

pub fn clear(name: &str, path: &str, http_only: bool, secure: bool) -> String {
    cookie_string(name, "", path, http_only, secure, true)
}

pub fn append(response: &mut Response, values: impl IntoIterator<Item = String>) {
    for value in values {
        if let Ok(value) = HeaderValue::from_str(&value) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
}
