# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service `auth` in
the `micro-payments-rs` workspace. Shared platform code and proto contracts
live in `crates/micro-payments-rs`; the auth domain lives here.

## Commands

```bash
cargo check -p auth
cargo test -p auth
cargo run -p auth
```

The service exposes `AuthService.*` to the gateway and `Auth.GetUser` to
notification over mTLS gRPC, and serves probes and metrics as `auth-ops`. With
the `micro` CLI:

```bash
micro call auth Auth.GetUser '{"id":"<user-id>"}' --transport grpc \
  --tls_ca <tls>/ca.pem --tls_cert <tls>/cert.pem --tls_key <tls>/key.pem
micro describe auth --json
micro describe auth-ops --json
```

Over mTLS, `AuthService.*` accepts client certificates from the `gateway` only,
and `Auth.GetUser` from the `notification` service only.

## Structure

- `src/handler` maps rust-micro RPCs to the domain: `auth_service.rs` holds
  `AuthService` with one file per gRPC method under `auth_service/`, and
  `get_user.rs` holds `Auth.GetUser`.
- `src/domain` holds users, token signing and rotation (`tokens`), and
  password hashing.
- `src/dao` holds the SQL access for users and refresh tokens.
- `src/lib.rs` exposes the layers and the auth migrations.
- `src/server.rs` builds the rust-micro gRPC service and the `auth-ops`
  listener with `rust_micro::service::Service::builder()` and
  `rust_micro::web::Service`.
- `src/main.rs` loads configuration, connects PostgreSQL, and runs the service
  lifecycle plus the mTLS internal listener.
- `tests/auth.rs` covers the domain and the gateway HTTP shapes over gRPC.

## Rules

- Keep request and response types `serde`-friendly with
  `#[derive(Debug, Serialize, Deserialize)]`.
- Put shared state in a custom `rust_micro::server::Handler` holding an `Arc`;
  `#[rust_micro::service]` creates a fresh receiver per request.
- Return `rust_micro::errors::Error` values instead of panicking in handlers.
- Do not edit build output or generated files.
- Run `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, and
  `cargo test --workspace` before finishing.

## References

- API docs: https://docs.rs/rust-micro
- Skill: `.claude/skills/rust-micro/SKILL.md`
