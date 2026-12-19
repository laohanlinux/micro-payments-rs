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

- `crates/micro-payments-rs`: shared domain, platform, DB migrations, proto
  contracts, and integration tests.
- `services/<name>`: one crate and binary per service (`auth`, `gateway`,
  `notification`, `transfer`, `wallet`, `webhook`).
- `tools/micro-payments-tools`: development and operations binaries (`devca`,
  `eventlog`, `webhook-receiver`, `chaos`).

If the `micro` CLI is installed, call the generated endpoint with:

```bash
micro call micro-payments-rs Greeter.Hello '{"name":"rust"}'
```

Inspect a running service's versions, endpoints, schemas, and nodes:

```bash
micro describe micro-payments-rs --json
micro describe micro-payments-rs --latest --json
micro describe micro-payments-rs --version <version> --json
```

## Golden path

- Keep request and response types `serde`-friendly:
  `#[derive(Debug, Serialize, Deserialize)]`.
- Add endpoints as public `async fn` methods inside the
  `#[rust_micro::service(name = "micro-payments-rs")]` impl block.
- Each public method becomes `<Type>.<method>` (for example `Greeter.Hello`).
- Handlers may take `(req)` or `(ctx, req)` and return
  `rust_micro::Result<Response>`.
- The receiver type must implement `Default`.
- Response types must implement both `Serialize` and `Deserialize`; the handler
  macro infers endpoint schemas from both directions.
- Prefer `#[rust_micro::service]`; use `#[rust_micro::handler]` only when you
  need to register handlers manually.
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
