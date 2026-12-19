# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service `gateway`
in the `micro-payments-rs` workspace. Shared domain and platform code lives in
`crates/micro-payments-rs`.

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

## Structure

- `src/service.rs` builds the `gateway` and `gateway-ops` listeners with
  `rust_micro::web::Service`.
- `src/main.rs` wires configuration, auth, rate limits, the gRPC clients for
  auth, wallet, transfer, and webhook, and graceful shutdown.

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
