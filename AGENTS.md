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
  `notification`, `transfer`, `wallet`, `webhook`), each scaffolded as a
  `micro-cli` rust-micro project with its own `AGENTS.md`,
  `.claude/skills/rust-micro/SKILL.md`, and rust-micro service definitions.
- `tools/micro-payments-tools`: development and operations binaries (`devca`,
  `eventlog`, `webhook-receiver`, `chaos`).

If the `micro` CLI is installed, call a JSON RPC endpoint over mTLS with:

```bash
micro call auth Auth.GetUser '{"id":"<user-id>"}' --transport grpc \
  --tls_ca <tls>/ca.pem --tls_cert <tls>/cert.pem --tls_key <tls>/key.pem
```

The client certificate must belong to an allowed peer (`notification` for
`Auth.GetUser`). `--tls_server_name` defaults to the called service.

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
