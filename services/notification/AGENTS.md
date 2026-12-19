# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service
`notification` in the `micro-payments-rs` workspace. Shared platform code and
proto contracts live in `crates/payments-shared`; the notification domain
lives here.

## Commands

```bash
cargo check -p notification
cargo test -p notification
cargo run -p notification
```

The service consumes transfer and wallet events from JetStream and calls
`AuthService.GetUser` over mTLS gRPC to resolve recipient emails. The probes
and metrics listener registers as `notification`. With the `micro` CLI:

```bash
micro describe notification --json
```

## Structure

- `src/config.rs` reads the service configuration.
- `src/domain` holds message composition, the user cache, the auth gRPC
  lookup, SMTP delivery, the delivery store and notifier, and JetStream
  consumption.
- `src/dao` holds the SQL access for notifications and dead letters.
- `db/migrations` holds the service's forward-only SQL migrations.
- `src/lib.rs` exposes the layers and the notification migrations.
- `src/server.rs` builds the `notification` listener with
  `rust_micro::web::Service`.
- `src/main.rs` wires configuration, PostgreSQL, JetStream consumers, the
  `AuthService.GetUser` gRPC client, and graceful shutdown.
- `tests/notification.rs` covers config, composition, cache, auth lookup,
  SMTP, delivery state, dead letters, JetStream consumption, and DAO queries.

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
