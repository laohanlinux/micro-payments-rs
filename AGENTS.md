# AGENTS.md

This project is a [`rust-micro`](https://docs.rs/rust-micro) service named
`micro-payments-rs`.

## Commands

```bash
cargo check
cargo test
cargo run -p gateway
cargo run -p admin
cd web/admin && npm ci && npm run build
```

## Layout

- `crates/payments-shared`: shared platform, migration runner, proto
  contracts, event/money contracts, and integration tests; service domains live
  in `services/<name>`.
- `contracts`: cross-language contracts; `currencies.json` is the single source
  of truth for currency minor-unit precision. After changing it, run
  `cd mobile && dart run tool/generate_currency_contract.dart`.
- `services/<name>`: one crate and binary per service (`admin`, `auth`,
  `gateway`, `notification`, `transfer`, `wallet`, `webhook`), each scaffolded
  as a `micro-cli` rust-micro project with its own `AGENTS.md`,
  `.claude/skills/rust-micro/SKILL.md`, `db/migrations` for its database
  migrations, and rust-micro service definitions.
- `web/admin`: React + TypeScript + Vite frontend for internal operations and
  risk staff; built assets are served by the `admin` service.
- `tools/micro-payments-tools`: development and operations binaries (`devca`,
  `eventlog`, `webhook-receiver`, `chaos`).
- `scripts/`, `deploy/`, `Dockerfile`, `docker-compose.yml`: local container
  deployment, dependency initialization, and secret generation; see
  `docs/deployment.md`.

The internal admin system consists of `services/admin` (stateless HTTP BFF and
static host) and `web/admin`. Operators bootstrap the first `admin` role with
`auth --set-roles <email> admin`; see `services/admin/AGENTS.md` and
`web/admin/README.md`.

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

- Architecture overview: `docs/architecture/README.md`
- API docs: https://docs.rs/rust-micro
- Architecture: https://github.com/rust-infra/rust-micro/blob/main/docs/ARCHITECTURE.md
- Examples: https://github.com/rust-infra/rust-micro/tree/main/examples

## Auto Memory

Record checkpoints in Auto Memory promptly; do not wait for the user to ask.
Store them in Auto Memory's configured checkpoint folder and include what
changed, affected files, branch/commit, verification commands and results,
open risks, and the exact resume command.

Checkpoint at least when:

- a migration, feature, or review fix reaches a verifiable milestone;
- before a risky refactor, handoff, long pause, commit, push, or when the
  conversation is getting long;
- after a decision changes a public API or wire behavior, or is likely to be
  revisited;
- before switching tasks or ending a long session.

Keep durable repository rules in this file or checked-in docs, not only in
Auto Memory. If Auto Memory is unavailable, say so instead of inventing a
checkpoint.
