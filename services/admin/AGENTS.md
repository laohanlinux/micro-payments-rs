# AGENTS.md

This crate is the `admin` service in the `micro-payments-rs` workspace. It is a
stateless HTTP API and static host for internal operations and risk staff. It
owns no database; business rules remain in `auth` and `transfer`.

## Commands

```bash
cargo check -p admin
cargo test -p admin
cargo run -p admin
```

For local development, generate the admin client certificate alongside the
other services:

```bash
cargo run -p micro-payments-tools --bin devca -- admin
```

The service exposes browser routes and `/api/*` as `admin`, plus probes and
metrics as `admin-ops`:

```bash
micro describe admin --json
micro describe admin-ops --json
```

## Configuration

| Environment | Default | Purpose |
| --- | --- | --- |
| `ADMIN_HTTP_ADDR` | `:8090` | Admin UI and `/api`; internal network only |
| `ADMIN_METRICS_ADDR` | `:9086` | `admin-ops` probes and metrics |
| `ADMIN_AUTH_ADDR` | `dns:///localhost:9082` | auth gRPC fallback |
| `ADMIN_TRANSFER_ADDR` | `dns:///localhost:9083` | transfer gRPC fallback |
| `ADMIN_AUTH_PUBLIC_KEY_FILE` | required | Ed25519 public key for access-token verification |
| `ADMIN_TLS_DIR` | `secrets/tls/admin` | mTLS client certificates, certificate name `admin` |
| `ADMIN_WEB_DIR` | `web/admin/dist` | Built React assets |
| `ADMIN_PUBLIC_ORIGIN` | `http://localhost:5173` | Exact browser origin for CSRF/Origin checks |
| `ADMIN_COOKIE_SECURE` | production `true`, development `false` | Cookie `Secure` flag |
| `ADMIN_TRUST_PROXY` | `false` | Trust first `X-Forwarded-For` entry for login limiting |
| `ADMIN_LOGIN_LIMIT` | `10` | Login attempts per client IP per minute |

Production must terminate TLS at an internal ingress/reverse proxy, restrict
the admin port to trusted networks, set `ADMIN_PUBLIC_ORIGIN` to the external
HTTPS origin, and set `ADMIN_TRUST_PROXY=true` when the ingress forwards client
IPs.

## Routes and security

- `POST /api/session`, `GET /api/session`, `POST /api/session/refresh`,
  `POST /api/session/logout` manage the browser session.
- `GET /api/reviews`, `GET /api/reviews/{id}`,
  `POST /api/reviews/{id}/approve`, and `POST /api/reviews/{id}/reject` require
  the `reviewer` role. Detail returns the transfer, risk decisions oldest
  first, and saga steps.
- `GET /api/transfers?state=&user_id=&cursor=&limit=` requires the `reviewer`
  role and proxies transfer history newest first with optional state and user
  filters.
- `GET /api/users?query=&role=&cursor=&limit=` and `PUT /api/users/{id}/roles`
  require the `admin` role. `role` filters by `admin`, `reviewer`, or `none`
  (users with no roles).
- `GET /api/audit?source=auth|transfer&query=&action=&from=&to=&cursor=&limit=`
  requires the `admin` role and proxies newest-first audit entries from the
  chosen service. `action` is an exact match; `from` and `to` are inclusive
  RFC3339 timestamps.
- Cookies: `admin_access` (`Path=/`, HttpOnly), `admin_refresh`
  (`Path=/api/session`, HttpOnly), `admin_csrf` (`Path=/`). All are
  `SameSite=Strict` and `Secure` when configured.
- Mutating requests require exact `Origin`; authenticated mutations also require
  `X-CSRF-Token` matching `admin_csrf`.
- Login and refresh reject accounts with neither `admin` nor `reviewer`, revoking
  the issued refresh-token family.
- Forward the user's access token to upstream RPCs; never log tokens, cookies,
  or credentials.

## Structure

- `src/config.rs`: `ADMIN_*` environment parsing and origin normalization.
- `src/app.rs`: router, state, middleware, static fallback.
- `src/session.rs`, `src/cookies.rs`: login/refresh/logout, cookie attributes,
  Origin/CSRF guards, current-user reads.
- `src/reviews.rs`, `src/transfers.rs`, `src/users.rs`, `src/audit.rs`:
  HTTP-to-gRPC translations.
- `src/static_files.rs`: built frontend serving with SPA fallback and traversal
  rejection.
- `src/middleware.rs`, `src/errors.rs`: login limiter, secure headers, body
  limits, upstream error mapping.
- `src/server.rs`, `src/main.rs`: listeners, mTLS clients, telemetry, lifecycle.
- `tests/admin.rs`: config and HTTP tests using in-memory fake gRPC services.

## Rules

- No database access and no business rules in this crate.
- Return `rust_micro::errors::Error`/`AppError` values instead of panicking in
  handlers.
- Keep the HTTP error contract `{"error":{"code","message","request_id"?,"fields"?}}`.
- Run `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`,
  and `cargo test --workspace` before finishing.
