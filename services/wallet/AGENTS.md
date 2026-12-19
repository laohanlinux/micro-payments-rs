# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service `wallet`
in the `micro-payments-rs` workspace. Shared domain and platform code lives in
`crates/micro-payments-rs`.

## Commands

```bash
cargo check -p wallet
cargo test -p wallet
cargo run -p wallet
```

The service exposes `WalletService.*` and `HoldService.*` over mTLS gRPC from
`proto/wallet/v1/wallet.proto` and serves its HTTP API as `wallet-web`. With
the `micro` CLI:

```bash
micro describe wallet --json
micro describe wallet-web --json
```

The generated RPC stubs use protobuf payloads; use the typed clients in
`micro_payments_rs::wallet::grpc` for calls. `micro call` and `micro stream`
send JSON payloads, while these generated handlers decode protobuf.

Over mTLS, `WalletService.*` accepts client certificates from `gateway` and
`HoldService.*` from `transfer`.

## Structure

- `src/service.rs` builds the rust-micro gRPC service and the `wallet-web`
  listener with `rust_micro::service::Service::builder()` and
  `rust_micro::web::Service`.
- `src/main.rs` wires configuration, PostgreSQL, JetStream, the outbox relay,
  the reconciliation job, and graceful shutdown.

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
