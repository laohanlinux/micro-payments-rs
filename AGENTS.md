# AGENTS.md

This project is a [`rust-micro`](https://docs.rs/rust-micro) service named
`micro-payments-rs`.

## Commands

```bash
cargo check
cargo test
cargo run -p gateway
```

## Layout

- `crates/micro-payments-rs`: shared platform, DB migrations, proto
  contracts, and integration tests; service domains live in `services/<name>`.
- `services/<name>`: one crate and binary per service (`auth`, `gateway`,
  `notification`, `transfer`, `wallet`, `webhook`), each scaffolded as a
  `micro-cli` rust-micro project with its own `AGENTS.md`,
  `.claude/skills/rust-micro/SKILL.md`, and rust-micro service definitions.
- `tools/micro-payments-tools`: development and operations binaries (`devca`,
  `eventlog`, `webhook-receiver`, `chaos`).

Inspect a running service's versions, endpoints, schemas, and nodes:

```bash
micro describe auth --json
micro describe wallet --json
micro describe gateway --json
```

## Golden path

- Each service crate is a complete rust-micro service: `src/service.rs` builds
  its `rust_micro::service::Service` and/or `rust_micro::web::Service`, and
  `src/main.rs` runs the lifecycle. See the service-local `AGENTS.md` and
  `.claude/skills/rust-micro/SKILL.md` before changing it.
- Keep request and response types `serde`-friendly:
  `#[derive(Debug, Serialize, Deserialize)]`.
- Stateless endpoints may be public `async fn` methods inside a
  `#[rust_micro::service(name = "...")]` impl block; each becomes
  `<Type>.<method>`, and the receiver type must implement `Default`.
- Stateful handlers (PostgreSQL pools, stores, clients, caches) implement
  `rust_micro::server::Handler` and own an `Arc`; register them with
  `rust_micro::service::Service::builder().handle(...)`.
- Use `rust_micro::web::Service` for HTTP listeners.
- For external drivers, enable the matching `rust-micro` feature and call
  `rust_micro::register_plugins()` before building `cmd::Config`.

## Rules

- Return `rust_micro::errors::Error` values instead of panicking in handlers.
- Do not edit build output or generated files.
- Prefer the `memory` registry/transport and `127.0.0.1:0` in tests so they do
  not depend on mDNS or external services.
- Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and
  `cargo test` before finishing.

## References

- API docs: https://docs.rs/rust-micro
- Architecture: https://github.com/rust-infra/rust-micro/blob/main/docs/ARCHITECTURE.md
- Examples: https://github.com/rust-infra/rust-micro/tree/main/examples

## Checkpoint

- 2026-12-19: Wallet gRPC migration and service reorganization. `WalletService`
  now serves create/get/balance/deposit/transfer/entries/statement/FX quotes
  and conversions; the gateway reaches wallet only over gRPC and preserves the
  public JSON/CSV responses, including `Idempotent-Replayed`. The wallet domain
  moved from `crates/micro-payments-rs` into `services/wallet` with `handler`
  (`WalletService` and `HoldService`), `domain`, and `dao` layers. The public
  wallet HTTP API is removed; `wallet-web` became `wallet-ops` for probes,
  metrics, debug, and the internal trial balance. Verified with `cargo fmt`,
  `cargo clippy --workspace --all-targets -- -D warnings`, and
  `cargo test --workspace`; database-backed tests skip without
  `MICRO_PAYMENTS_TEST_DATABASE_URL`.
