# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service `gateway`
in the `micro-payments-rs` workspace. Shared platform code and proto contracts
live in `crates/micro-payments-rs`; the gateway domain lives here.

## Commands

```bash
cargo check -p gateway
cargo test -p gateway
cargo run -p gateway
```

The public HTTP listener registers as `gateway`; probes and metrics register as
`gateway-ops`. With the `micro` CLI:

```bash
micro describe gateway --json
micro describe gateway-ops --json
```

The gateway only translates HTTP JSON/CSV to the auth, wallet, transfer, and
webhook services over mTLS gRPC; business rules stay in those services.

## Structure

- `src/config.rs` reads the service configuration.
- `src/auth.rs`, `src/wallet.rs`, `src/transfer.rs`, and `src/webhook.rs`
  translate each service's gRPC protobuf messages to the public HTTP shapes.
- `src/router.rs` wires the public and private routes, auth, timeouts, CORS,
  rate limits, and body limits, and exposes `GatewayConfig` and `new`.
- `src/cors.rs`, `src/ratelimit.rs`, and `src/errors.rs` hold cross-cutting
  HTTP behavior and map rust-micro service errors to HTTP responses.
- `src/lib.rs` exposes the modules and gateway constructors.
- `src/server.rs` builds the `gateway` and `gateway-ops` listeners with
  `rust_micro::web::Service`.
- `src/main.rs` wires configuration, the JWT verifier, rate limits, the gRPC
  clients for auth, wallet, transfer, and webhook, both listeners, and graceful
  shutdown.
- `tests/gateway.rs` covers config, error mapping, CORS, rate limits, auth,
  and each service's HTTP translation; `tests/common` mints test tokens.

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
