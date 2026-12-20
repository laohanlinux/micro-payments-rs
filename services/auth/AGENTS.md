# AGENTS.md

This crate is the [`rust-micro`](https://docs.rs/rust-micro) service `auth` in
the `micro-payments-rs` workspace. Shared platform code and proto contracts
live in `crates/payments-shared`; the auth domain lives here.

## Commands

```bash
cargo check -p auth
cargo test -p auth
cargo run -p auth
```

The service exposes `AuthService` over mTLS gRPC to the gateway, notification,
and admin service, and serves probes and metrics as `auth-ops`. With the `micro`
CLI:

```bash
micro describe auth --json
micro describe auth-ops --json
```

Over mTLS, the gateway may call public auth RPCs; the `admin` service may call
`Login`, `Refresh`, `Logout`, `Me`, `ListUsers`, `SetUserRoles`, and
`ListAuditLog`; only `notification` may call `AuthService.GetUser`.
`ListUsers`, `SetUserRoles`, and `ListAuditLog` verify the caller's current
database admin role on every call, and an admin cannot change their own roles.
`ListUsers` supports an exact `role` filter (`admin`, `reviewer`, or `none` for
users with no roles). `ListAuditLog` returns audit entries newest first with an
opaque keyset cursor,
a case-insensitive match on actor, action, or target, an exact `action` filter,
and optional inclusive `from`/`to` timestamps.

Roles are `admin` and `reviewer` (both may be held). Role changes are recorded
in `audit_log`; `auth_app` has insert and read-only select access, with rows
remaining append-only. The first admin is granted with:

```bash
auth --set-roles <email> admin[,reviewer]
```

The command reads `AUTH_DATABASE_URL`, applies the same validation and audit,
prints the user id/email/roles, and exits.

## Structure

- `src/handler/auth_service.rs` implements `AuthService` and registers its
  generated handlers.
- `src/domain` holds users, role validation/canonical ordering (`roles`), user
  and audit list cursors, token signing and rotation (`tokens`), and
  password hashing.
- `src/dao` holds the SQL access for users, refresh tokens, and audit writes/reads.
- `src/cli.rs` parses the `--set-roles` maintenance command.
- `db/migrations` holds the service's forward-only SQL migrations, including
  the admin/reviewer role constraint, column-level `roles` grant, append-only
  `audit_log`, and its read-only indexes/grant for the admin API.
- `src/lib.rs` exposes the layers and the auth migrations.
- `src/server.rs` builds the rust-micro gRPC service and the `auth-ops`
  listener with `rust_micro::service::Service::builder()` and
  `rust_micro::web::Service`.
- `src/main.rs` loads configuration, connects PostgreSQL, and runs the service
  lifecycle plus the mTLS internal listener.
- `tests/auth.rs` covers the domain and the gateway HTTP shapes over gRPC.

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
