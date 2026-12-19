# Admin Management System Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build an internal admin management system with transfer review and user role management for operations and risk teams.

**Architecture:** Add a stateless `services/admin` Rust HTTP BFF that authenticates browser sessions with HttpOnly cookies, validates access tokens, and proxies to `auth` and `transfer` over mTLS. Extend `auth` and `transfer` with new protobuf RPCs, role constraints, audit logging, and review queue queries. Add a React + TypeScript + Vite frontend in `web/admin`, served same-origin by the admin service in production.

**Tech Stack:** Rust 2024 workspace, `rust-micro` gRPC/web, axum, sqlx/PostgreSQL, prost/protobuf, React, TypeScript, Vite, Vitest, React Testing Library.

**Spec:** `docs/superpowers/specs/2026-12-19-admin-management-system-design.md`

## Global Constraints

- Base is the `auth-grpc` workspace at `ea23498`.
- Follow existing crate layout, `rust-micro` service patterns, `payments-shared` platform helpers, and forward-only migrations (`*.up.sql` / `*.down.sql`).
- Roles are exactly `admin` and `reviewer`; both may be held together; neither implies the other.
- Auth admin RPCs authorize against current database roles; admin cannot modify their own roles.
- Admin service is stateless, no database, no Redis; internal-only; mTLS client cert name is `admin`.
- Browser cookies: `admin_access` (`Path=/`), `admin_refresh` (`Path=/api/session`), `admin_csrf` (`Path=/`), `HttpOnly` on access/refresh, `SameSite=Strict`, `Secure` in production.
- Mutating requests require exact `Origin == ADMIN_PUBLIC_ORIGIN`; authenticated mutations also require `X-CSRF-Token` equal to `admin_csrf` cookie.
- API error body: `{"error":{"code","message","request_id"?,"fields"?}}`. Unknown JSON fields are rejected.
- Do not commit unless the user asks.

## Review Focus

- A malformed or missing `Origin` on login, refresh, logout, or action must return 403 rather than mutating state.
- Admin token with no `reviewer`/`admin` role must be revoked on login/refresh, not just hidden in UI.
- Revoked admin must immediately lose admin RPC access even with an unexpired JWT.
- Refresh rotation race between tabs must not revoke the whole family when Web Locks are available; same-page concurrent 401s must trigger one refresh request.
- Path traversal and `%2e%2e` in static asset paths must never read outside `ADMIN_WEB_DIR`.

---

### Task 1: Shared role vocabulary

**Files:**
- Modify: `crates/payments-shared/src/platform/authn.rs`
- Test: `crates/payments-shared/tests/authn.rs`

**Interfaces:**
- Produces: `pub enum Role { Admin, Reviewer }` with `Role::ALL`, `Role::as_str`, `Role::parse`, `Ord/Eq/Hash`, serde snake_case; `User::has_role(&self, Role) -> bool`.

- [ ] **Step 1: Write failing tests** for `Role::parse("admin")`, unknown role, `Role::as_str`, normalization/order, and `User::has_role`.
- [ ] **Step 2: Run `cargo test -p payments-shared --test authn`** and confirm failure.
- [ ] **Step 3: Implement `Role` and `User::has_role`** in `platform/authn.rs`.
- [ ] **Step 4: Run the same test** and confirm pass.

### Task 2: Auth database migration and role domain

**Files:**
- Create: `services/auth/db/migrations/000004_admin_roles.up.sql`
- Create: `services/auth/db/migrations/000004_admin_roles.down.sql`
- Create: `services/auth/src/domain/roles.rs`
- Create: `services/auth/src/dao/audit.rs`
- Modify: `services/auth/src/dao/user.rs`
- Modify: `services/auth/src/dao/mod.rs`
- Modify: `services/auth/src/domain/service.rs`
- Modify: `services/auth/src/domain/mod.rs`
- Modify: `services/auth/src/lib.rs`
- Test: `services/auth/tests/auth.rs`

**Interfaces:**
- Produces: `ManagedUser { id, email, roles, created_at }`, `UserPage { users, next_cursor }`, `Service::list_users(query, cursor, limit) -> Result<UserPage, AppError>`, `Service::set_roles(actor: Uuid, target: Uuid, roles: &[String]) -> Result<ManagedUser, AppError>`, `Service::set_roles_by_email(email, roles) -> Result<ManagedUser, AppError>`, `Service::is_admin(id) -> Result<bool, AppError>`.
- Migration: allow `admin`/`reviewer`, column-level `GRANT UPDATE (roles) ON users TO auth_app`, `audit_log` insert-only for `auth_app`.

- [ ] **Step 1: Add migration** with new check constraint, column-level grant, and audit table; add down migration; register version 4.
- [ ] **Step 2: Add failing Postgres-backed tests** for role constraint, list/search/pagination, role update audit, self-change forbidden, unknown role, unknown user, revoke admin via `is_admin`, and CLI-by-email path.
- [ ] **Step 3: Implement DAO queries** (`list_users`, `get_user_for_update`, `update_user_roles`, audit insert) and cursor encode/decode local to auth.
- [ ] **Step 4: Implement roles normalization and service methods**; validate limit 1..=100 default 20, cursor errors, canonical role order, transaction with `FOR UPDATE` and audit before/after; `work_dir` load from DB for every admin check.
- [ ] **Step 5: Run `cargo test -p auth`** (DB tests skip without env; record result).

### Task 3: Auth protobuf RPCs, handler, mTLS rules, and bootstrap CLI

**Files:**
- Modify: `crates/payments-shared/proto/auth/v1/auth.proto`
- Modify: `services/auth/src/handler/auth_service.rs`
- Modify: `services/auth/src/server.rs`
- Modify: `services/auth/src/main.rs`
- Create: `services/auth/src/cli.rs`
- Modify: `services/auth/src/lib.rs`
- Test: `services/auth/tests/auth.rs`

**Interfaces:**
- Produces: `AuthService.ListUsers`, `AuthService.SetUserRoles`; mTLS rules: admin-only for new RPCs, `gateway` + `admin` for `Login/Refresh/Logout/Me`; CLI `auth --set-roles <email> <admin|reviewer>[,...]`.
- Handler maps `AdminUser` with `id`, `email`, `roles`, `created_at`; errors follow `AppError`.

- [ ] **Step 1: Add proto messages/RPCs** and regenerate via build.
- [ ] **Step 2: Write failing tests** for `ListUsers`/`SetUserRoles` handler behavior (including immediate revoked-admin rejection), CLI argument parsing/failure modes, and mTLS rule presence.
- [ ] **Step 3: Implement handler methods** using verifier + current DB role check, validation, self-change 403.
- [ ] **Step 4: Update server authorizer rules** with exact endpoint rules overriding prefix rules.
- [ ] **Step 5: Implement `--set-roles` CLI** before full service startup; require DB URL, apply same role normalization/audit, print result and exit.
- [ ] **Step 6: Run `cargo test -p auth` and `cargo check -p auth`**.

### Task 4: Transfer review queue domain, DAO, and migration

**Files:**
- Create: `services/transfer/db/migrations/000007_review_queue_index.up.sql`
- Create: `services/transfer/db/migrations/000007_review_queue_index.down.sql`
- Create: `services/transfer/src/domain/pagination.rs`
- Modify: `services/transfer/src/dao/transfer.rs`
- Modify: `services/transfer/src/dao/mod.rs`
- Modify: `services/transfer/src/domain/model.rs`
- Modify: `services/transfer/src/domain/service.rs`
- Modify: `services/transfer/src/domain/mod.rs`
- Modify: `services/transfer/src/lib.rs`
- Test: `services/transfer/tests/transfer.rs`

**Interfaces:**
- Produces: `ReviewTransfer { transfer, risk_reasons, review_requested_at }`, `ReviewQueue { transfers, next_cursor }`, `Service::list_review(cursor, limit) -> Result<ReviewQueue, AppError>`; DAO `list_review_transfers`, `latest_review_decisions`; partial index `transfers_in_review_queue_idx`.

- [ ] **Step 1: Add migration** and register version 7.
- [ ] **Step 2: Write failing tests** for only `in_review`, oldest-first ordering, cursor pagination, risk reasons, limit validation, malformed cursor.
- [ ] **Step 3: Implement DAO queries** and local cursor encode/decode.
- [ ] **Step 4: Implement service method** with limit default 20 max 100 and risk reason join/merge.
- [ ] **Step 5: Run `cargo test -p transfer`** (DB tests gated as existing).

### Task 5: Transfer protobuf RPC, handler, and mTLS rules

**Files:**
- Modify: `crates/payments-shared/proto/transfer/v1/transfer.proto`
- Modify: `services/transfer/src/handler/transfer_service.rs`
- Modify: `services/transfer/src/server.rs`
- Test: `services/transfer/tests/transfer.rs`

**Interfaces:**
- Produces: `ListReviewTransfers` RPC with `ReviewTransfer` response; handler requires reviewer role and returns mapped transfer, `user_id`, risk reasons, `review_requested_at`. Authorizer: `ListReviewTransfers` -> `admin`; `ApproveTransfer`/`RejectTransfer` -> `admin` and `ops`; existing gateway rules unchanged.

- [ ] **Step 1: Add proto messages/RPC**.
- [ ] **Step 2: Write failing handler tests** for queue mapping and role/auth failures.
- [ ] **Step 3: Implement handler method** using existing reviewer check and domain list.
- [ ] **Step 4: Update authorizer rules** and document matrix.
- [ ] **Step 5: Run `cargo test -p transfer`**.

### Task 6: Admin service crate skeleton, config, and lifecycle

**Files:**
- Create: `services/admin/Cargo.toml`
- Create: `services/admin/src/lib.rs`
- Create: `services/admin/src/config.rs`
- Create: `services/admin/src/server.rs`
- Create: `services/admin/src/main.rs`
- Modify: `Cargo.toml`

**Interfaces:**
- Produces: `Config` with env vars documented in spec; `AdminConfig` struct with optional auth/transfer clients, verifier, origin, cookie/security/web settings; `admin::new(AdminConfig) -> Router`; `server::web`; `NAME = "admin"`, `OPS_NAME = "admin-ops"`.

- [ ] **Step 1: Add crate + workspace member**.
- [ ] **Step 2: Write failing config tests** for defaults, required key, invalid origin/limit, production cookie default.
- [ ] **Step 3: Implement config parsing/validation**.
- [ ] **Step 4: Implement server/main lifecycle** (logging, telemetry, probes/metrics, graceful shutdown, mTLS clients via `FallbackRegistry`, `ADMIN_*` config).
- [ ] **Step 5: Run `cargo check -p admin`**.

### Task 7: Admin session, HTTP security, and static serving

**Files:**
- Create: `services/admin/src/session.rs`
- Create: `services/admin/src/cookies.rs`
- Create: `services/admin/src/errors.rs`
- Create: `services/admin/src/static_files.rs`
- Create: `services/admin/src/middleware.rs`
- Create: `services/admin/src/app.rs`
- Modify: `services/admin/src/lib.rs`
- Test: `services/admin/tests/admin.rs`

**Interfaces:**
- Produces: session routes `POST /api/session`, `GET /api/session`, `POST /api/session/refresh`, `POST /api/session/logout`; cookie constants; origin/CSRF guard; login rate limiter; `errors::from_rpc`; static file handler with SPA fallback and traversal rejection; secure headers.
- Produces HTTP JSON shapes from spec.

- [ ] **Step 1: Write failing HTTP tests** with fake auth/transfer gRPC for login success/no-role revoke, cookies attributes, session read, refresh rotation + CSRF, logout, origin mismatch, login rate limit, malformed JSON, static asset + SPA + traversal.
- [ ] **Step 2: Implement cookies/session/origin/CSRF** and auth flows.
- [ ] **Step 3: Implement error mapping, rate limiter, middleware, static files**.
- [ ] **Step 4: Wire `admin::new`** with all routes and state.
- [ ] **Step 5: Run `cargo test -p admin`**.

### Task 8: Admin review and user role endpoints

**Files:**
- Create: `services/admin/src/reviews.rs`
- Create: `services/admin/src/users.rs`
- Modify: `services/admin/src/app.rs`
- Test: `services/admin/tests/admin.rs`

**Interfaces:**
- Produces: `GET /api/reviews`, `POST /api/reviews/{id}/approve`, `POST /api/reviews/{id}/reject`, `GET /api/users`, `PUT /api/users/{id}/roles`; forwards access token, request id, trace, deadline; maps proto/JSON/errors.

- [ ] **Step 1: Write failing tests** for role gates (reviewer/admin), list mapping/pagination, approve/reject note forwarding, user list/search, set roles, upstream 403/409/422 mapping, no client configured 500.
- [ ] **Step 2: Implement reviews and users handlers**.
- [ ] **Step 3: Run `cargo test -p admin`**.

### Task 9: Frontend scaffold, API client, and session UI

**Files:**
- Create: `web/admin/package.json`
- Create: `web/admin/index.html`
- Create: `web/admin/vite.config.ts`
- Create: `web/admin/tsconfig.json`
- Create: `web/admin/src/main.tsx`
- Create: `web/admin/src/App.tsx`
- Create: `web/admin/src/api.ts`
- Create: `web/admin/src/types.ts`
- Create: `web/admin/src/styles.css`
- Create: `web/admin/src/components/AppShell.tsx`
- Create: `web/admin/src/components/Modal.tsx`
- Create: `web/admin/src/pages/Login.tsx`
- Create: `web/admin/src/test/setup.ts`
- Test: `web/admin/src/api.test.ts`
- Test: `web/admin/src/App.test.tsx`

**Interfaces:**
- Produces API client: same-origin credentials, CSRF header, single-flight + Web Locks refresh on 401, typed errors, session/user/review functions.
- Produces login page, session provider, role-based shell/nav, logout, access-denied state.

- [ ] **Step 1: Scaffold Vite React TS project** with dev proxy `/api` -> `http://127.0.0.1:8090`, typecheck/build/test scripts.
- [ ] **Step 2: Write failing API tests** for CSRF header, 401 refresh retry, concurrent single-flight, error shape.
- [ ] **Step 3: Implement API client/types**.
- [ ] **Step 4: Write failing UI tests** for login errors/success and role-based navigation.
- [ ] **Step 5: Implement App/session/login/shell**.
- [ ] **Step 6: Run `npm test`, `npm run typecheck`, `npm run build`**.

### Task 10: Frontend review page

**Files:**
- Create: `web/admin/src/pages/Reviews.tsx`
- Test: `web/admin/src/pages/Reviews.test.tsx`
- Modify: `web/admin/src/App.tsx`

**Interfaces:**
- Route `/reviews`; loads pages with cursor stack, displays queue details, approve/reject modal with required note, handles conflict refresh, loading/empty/error states.

- [ ] **Step 1: Write failing component tests** for queue rendering, required note, approve/reject request, conflict refresh, pagination.
- [ ] **Step 2: Implement `Reviews` page and modal flow**.
- [ ] **Step 3: Wire route/nav**.
- [ ] **Step 4: Run frontend tests/typecheck/build**.

### Task 11: Frontend users and roles page

**Files:**
- Create: `web/admin/src/pages/Users.tsx`
- Test: `web/admin/src/pages/Users.test.tsx`
- Modify: `web/admin/src/App.tsx`

**Interfaces:**
- Route `/users` (admin only); debounced email search, cursor pagination, role edit modal with `admin`/`reviewer` checkboxes, self-row edit disabled, save/errors/update.

- [ ] **Step 1: Write failing component tests** for list/search, self disabled, role save, field error display.
- [ ] **Step 2: Implement `Users` page**.
- [ ] **Step 3: Run frontend tests/typecheck/build**.

### Task 12: Documentation and full verification

**Files:**
- Modify: `AGENTS.md`
- Modify: `services/auth/AGENTS.md`
- Modify: `services/transfer/AGENTS.md`
- Create: `services/admin/AGENTS.md`
- Create: `web/admin/README.md`
- Modify: `docs/architecture/README.md`
- Modify: `docs/architecture/sequences.md` (add admin review/role flows)

- [ ] **Step 1: Update architecture topology, service/port tables, authz matrix, ports, admin bootstrap and frontend build docs.**
- [ ] **Step 2: Run `cargo fmt --all`.**
- [ ] **Step 3: Run `cargo clippy --workspace --all-targets -- -D warnings`.**
- [ ] **Step 4: Run `cargo test --workspace`.**
- [ ] **Step 5: In `web/admin`, run `npm run typecheck`, `npm run test`, `npm run build`.**
- [ ] **Step 6: Record actual verification results and skipped Postgres integration tests in the final report.**
