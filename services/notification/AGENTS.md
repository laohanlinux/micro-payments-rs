# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service
`notification` in the `micro-payments-rs` workspace. Shared domain and platform
code lives in `crates/micro-payments-rs`.

## Commands

```bash
cargo check -p notification
cargo test -p notification
cargo run -p notification
```

The probes and metrics listener registers as `notification`. With the `micro`
CLI:

```bash
micro describe notification --json
```

## Structure

- `src/service.rs` builds the `notification` listener with
  `rust_micro::web::Service`.
- `src/main.rs` wires configuration, PostgreSQL, JetStream consumers, the
  `AuthService.GetUser` gRPC client, and graceful shutdown.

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
