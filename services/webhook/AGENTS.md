# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service `webhook`
in the `micro-payments-rs` workspace. Shared platform code and proto contracts
live in `crates/payments-shared`; the webhook domain lives here.

## Commands

```bash
cargo check -p webhook
cargo test -p webhook
cargo run -p webhook
```

The service exposes `WebhookService` (endpoints, deliveries, and replays) over
mTLS gRPC from `proto/webhook/v1/webhook.proto`, and serves probes, metrics,
and debug endpoints as `webhook-ops`. With the `micro` CLI:

```bash
micro describe webhook --json
micro describe webhook-ops --json
```

The generated RPC stubs use protobuf payloads; use the typed client in
`webhook::handler` (`WebhookServiceClient`) for calls. `micro call` sends JSON
payloads, while these generated handlers decode protobuf.

Over mTLS, only `gateway` may call `WebhookService.*`.

## Structure

- `src/handler/webhook_service.rs` implements `WebhookService` and registers
  its generated handlers.
- `src/handler/common.rs` holds caller authentication and request context for
  the gRPC handlers.
- `src/domain` holds endpoint and delivery operations, JetStream fan-out, the
  delivery worker, URL safety rules, and Standard Webhooks signing.
- `src/receiver.rs` is the example merchant-side receiver used by the
  `webhook-receiver` tool.
- `src/dao` holds the SQL access for endpoints and deliveries.
- `db/migrations` holds the service's forward-only SQL migrations.
- `src/lib.rs` exposes the layers, the webhook migrations, and the signing
  helpers.
- `src/server.rs` builds the rust-micro gRPC service and the `webhook-ops`
  listener with `rust_micro::service::Service::builder()` and
  `rust_micro::web::Service`.
- `src/main.rs` wires configuration, PostgreSQL, JetStream fan-out, the
  delivery worker, and graceful shutdown.
- `tests/webhook.rs` covers config, signatures, URL rules, the worker,
  fan-out, gRPC handlers, and DAO queries; `tests/receiver.rs` covers the
  example receiver.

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
