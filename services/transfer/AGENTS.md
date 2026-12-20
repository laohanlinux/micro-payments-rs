# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service `transfer`
in the `micro-payments-rs` workspace. Shared platform code and proto contracts
live in `crates/payments-shared`; the transfer domain lives here.

## Commands

```bash
cargo check -p transfer
cargo test -p transfer
cargo run -p transfer
```

The service exposes `TransferService` (transfers and review verdicts) over mTLS
gRPC from `proto/transfer/v1/transfer.proto`, and serves probes, metrics, and
debug endpoints as `transfer-ops`. With the `micro` CLI:

```bash
micro describe transfer --json
micro describe transfer-ops --json
```

The generated RPC stubs use protobuf payloads; use the typed client in
`transfer::handler` (`TransferServiceClient`) for calls. `micro call` sends JSON
payloads, while these generated handlers decode protobuf.

Over mTLS, `TransferService.CreateTransfer` and `TransferService.GetTransfer`
accept client certificates from `gateway`; `admin` may call
`TransferService.ListReviewTransfers`, `ListTransfers`,
`GetReviewTransferDetail`, `ListAuditLog`, `ApproveTransfer`, and
`RejectTransfer`; `ops` may call `ApproveTransfer` and `RejectTransfer`. All
review methods require a bearer token with the `reviewer` role; `ListAuditLog`
requires the `admin` role. `ListReviewTransfers` returns in-review transfers
oldest first with the latest risk review reasons and uses an opaque keyset
cursor. `ListTransfers` returns history newest first, optionally filtered by
state and user ID, with the same risk context and cursor format.
`GetReviewTransferDetail` returns a transfer with its latest review context,
risk decisions oldest first, and saga steps. `ListAuditLog` returns audit
entries newest first with an opaque keyset cursor, a case-insensitive match on
actor, action, or target, an exact `action` filter, and optional inclusive
`from`/`to` timestamps; `transfer_app` has read-only select access with
rows remaining append-only.

## Structure

- `src/handler/transfer_service.rs` implements `TransferService` and registers
  its generated handlers.
- `src/handler/common.rs` holds caller authentication, request context, and
  replay metadata for the gRPC handlers.
- `src/domain` holds transfers and saga state, risk rules, the velocity
  counter, wallet calls, the saga orchestrator, review, transfer history,
  review detail/audit queries, request validation, and the TRANSFER event
  stream configuration.
- `src/dao` holds the SQL access for transfers, saga steps, risk decisions,
  the audit log, and the outbox.
- `db/migrations` holds the service's forward-only SQL migrations, including
  the in-review queue partial index, transfer history indexes, and audit log
  read-only index/grant.
- `src/lib.rs` exposes the layers and the transfer migrations.
- `src/server.rs` builds the rust-micro gRPC service and the `transfer-ops`
  listener with `rust_micro::service::Service::builder()` and
  `rust_micro::web::Service`.
- `src/main.rs` wires configuration, PostgreSQL, JetStream, the wallet gRPC
  client, the saga orchestrator, the outbox relay, and graceful shutdown.
- `tests/transfer.rs` covers config, the domain, gRPC handlers, and DAO
  queries.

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
