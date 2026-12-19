# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service `wallet`
in the `micro-payments-rs` workspace. Shared platform code and proto contracts
live in `crates/payments-shared`; the wallet domain lives here.

## Commands

```bash
cargo check -p wallet
cargo test -p wallet
cargo run -p wallet
```

The service exposes `WalletService` (wallets, deposits, entries, statements,
FX, and transfers) and `HoldService` over mTLS gRPC from
`proto/wallet/v1/wallet.proto`, and serves probes, metrics, debug, and the
internal trial-balance CSV as `wallet-ops`. With the `micro` CLI:

```bash
micro describe wallet --json
micro describe wallet-ops --json
```

The generated RPC stubs use protobuf payloads; use the typed clients in
`wallet::handler` (`WalletServiceClient`, `HoldServiceClient`) for calls.
`micro call` and `micro stream` send JSON payloads, while these generated
handlers decode protobuf.

Over mTLS, `WalletService.*` accepts client certificates from `gateway` and
`HoldService.*` from `transfer`.

## Structure

- `src/handler/wallet_service.rs` implements `WalletService` and registers its
  generated handlers.
- `src/handler/hold_service.rs` implements `HoldService` and registers its
  generated handlers.
- `src/handler/ops.rs` serves the internal trial-balance CSV over mTLS for
  `ops`.
- `src/domain` holds accounts, ledger postings, holds, FX quotes, events, and
  the transactional store.
- `src/dao` holds the SQL access for accounts, ledger, holds, FX quotes, and
  the outbox.
- `src/jobs.rs` holds scheduled job runs and leader election.
- `db/migrations` holds the service's forward-only SQL migrations.
- `src/lib.rs` exposes the layers, the wallet migrations, and
  `reconcile_job`.
- `src/server.rs` builds the rust-micro gRPC service and the `wallet-ops`
  listener with `rust_micro::service::Service::builder()` and
  `rust_micro::web::Service`.
- `src/main.rs` wires configuration, PostgreSQL, JetStream, the outbox relay,
  the reconciliation job, and graceful shutdown.
- `tests/wallet.rs`, `tests/grpc.rs`, and `tests/gateway_wallet.rs` cover the
  domain, DAO, gRPC handlers, and gateway translation.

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
