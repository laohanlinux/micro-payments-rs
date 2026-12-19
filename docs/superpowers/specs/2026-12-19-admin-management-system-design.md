# 后台管理系统设计：转账审核与用户角色管理

日期：2026-12-19
状态：待批准

## 背景与目标

内部运营和风控需要一个后台管理系统，处理人工操作。第一版只做两件事：

- **转账审核**：查看等待人工审核（`in_review`）的转账队列和风险原因，填写原因后批准或拒绝。
- **用户角色管理**：按邮箱查找用户，授予或撤销 `reviewer` 和 `admin` 角色。

现状：

- `auth` 的 `users.roles` 只允许 `reviewer`，且 `auth_app` 没有更新用户的权限；没有列出用户或修改角色的 RPC。
- `transfer` 已有 `ApproveTransfer` / `RejectTransfer`，但只能按转账 ID 操作且只允许 `ops` 证书；没有待审核队列查询，`GetTransfer` 按当前用户隔离。
- reviewer 的审核动作已经写入 `transfer` 的 `risk_decisions` 和 `audit_log`，这一行为保留。
- 角色在签发 access token 时写入 JWT；现有 access token 默认有效 15 分钟。

## 目标与非目标

### 目标

- 浏览器可用的内部后台，登录后按角色展示转账审核和用户管理页面。
- 新增独立的 `admin` 后台 API 服务，不访问数据库，不承担业务规则，只做会话、HTTP 边界和 gRPC 转发。
- 增加 `admin` 角色管理用户角色；`reviewer` 继续负责转账审核。两个角色可以同时持有，互不隐含。
- 角色变更写入审计日志。
- 第一个 `admin` 通过受支持的运维命令授予，不要求手工改库。
- 本地开发和部署说明、架构文档、测试同步更新。

### 非目标

- 不管理钱包、账本、Webhook、通知、商户配置或系统配置。
- 不提供审计日志查询页面。
- 不做 SSO、密码重置、用户冻结或删除。
- 不修改转账状态机、风控规则或审核超时逻辑。
- 不让浏览器持有 mTLS 客户端证书；不让后台服务直接连接业务数据库。

### 反目标（即使技术上能运行也算失败）

- 把高权限后台挂在公网 gateway 上，或通过公网路由暴露。
- 在浏览器保存长期有效、可被脚本读取的访问令牌。
- 客户端直接传入 actor 身份；所有 actor 必须来自已验证的 access token。
- 管理员可以修改自己的角色并把自己锁在后台之外。
- 新增接口跳过 `transfer` / `auth` 原有的服务端授权，只依赖前端隐藏按钮。

## 约束

- 工作基于 `auth-grpc` 分支的当前代码（`ea23498`）。
- 每个服务保持独立 crate、独立配置、独立生命周期；共享契约放在 `crates/payments-shared/proto`，平台代码放在 `crates/payments-shared/src/platform`。
- 服务间 gRPC 使用现有 mTLS 与 `grpc_authorizer` 规则；新客户端证书名为 `admin`。
- 后台页面使用 React + TypeScript + Vite；不引入后端模板引擎。
- 生产环境同源提供页面和 `/api`，避免跨域和第三方 Cookie。开发环境由 Vite 代理 `/api`。
- 新的外部输入（HTTP JSON、查询参数、gRPC 请求、角色名、游标）在边界校验；内部类型保持严格。
- 迁移是 forward-only，保持现有 `*.up.sql` / `*.down.sql` 和 `MIGRATIONS` 列表约定。

## 方案比较

1. **扩展现有 gateway**：把 `/admin` 页面和 API 放进 gateway。改动最少，但高权限后台和公网入口混在一起，transfer 还要对 gateway 证书放开审核 RPC，内部 mTLS 监听也不能直接被浏览器访问。未采用。
2. **新建 admin 服务并服务端渲染页面**：没有 Node 构建，但页面交互和后续扩展受限。未采用。
3. **新建 admin API 服务 + 独立 React/Vite 前端（采用）**：后台 API 独立部署、独立边界，前端可以独立开发和构建。代价是新增服务、前端工程和 `admin` 证书。生产由 admin 服务同源托管 `web/admin` 的构建产物，避免 CORS、Cookie 和两套鉴权。

## 架构

```mermaid
flowchart LR
    Browser[运营/风控浏览器] -->|HTTPS 同源页面与 /api| Admin[admin API]
    Admin -->|mTLS gRPC admin 证书| Auth[auth]
    Admin -->|mTLS gRPC admin 证书| Transfer[transfer]
    Transfer -->|既有审核逻辑| DB[(transfer DB)]
    Auth -->|既有用户与 token 逻辑| AuthDB[(auth DB)]
```

- `services/admin`：无数据库。负责登录会话、Cookie 安全、CSRF、角色门槛、HTTP JSON 和到 `auth` / `transfer` 的 gRPC 调用；生产环境同时托管前端静态文件与 SPA 回退。
- `web/admin`：React + TypeScript + Vite 前端，包含登录、转账审核、用户角色三个页面。
- `services/auth`：新增列用户、改角色 RPC、角色约束和审计；首位管理员通过 auth 二进制的运维参数授予。
- `services/transfer`：新增待审核队列 RPC；审核逻辑不变。
- `crates/payments-shared/proto`：扩展 auth、transfer 的 protobuf 契约（仅新增字段、消息和 RPC）。

### 角色模型

新增两个显式角色，跨服务用同一个枚举/常量表示（序列化仍是字符串，保持 proto 和 JWT 兼容）：

| 角色 | 能力 |
| --- | --- |
| `reviewer` | 查看待审核转账队列；批准或拒绝转账并填写原因 |
| `admin` | 列出/搜索用户；授予或撤销用户角色 |

- 两个角色可同时持有；`admin` 不自动拥有 `reviewer` 能力。
- 至少持有其中一个角色才能登录后台。无角色账号登录时签发出来的 token 立即通过 `AuthService.Logout` 撤销，并返回 403。
- `admin` 不能修改自己的角色（包括移除或增加），避免自锁；其他管理员可修改其角色。
- 角色集合写入前去重并按固定顺序规范化。未知角色名返回 422 字段错误。数据库 `CHECK` 只允许这两个角色。
- `auth` 的用户管理 RPC 每次从数据库读取调用者当前角色再判断是否为 `admin`，所以撤销管理员权限立即阻断管理接口。`transfer` 仍只验证 JWT 中的 `reviewer`，撤销 reviewer 最长在 access token 过期后生效（默认 15 分钟）。后台前端以 JWT 角色决定显示哪些导航；接口返回 403 时页面显示无权限并刷新会话。

### 首发管理员

`auth` 二进制增加管理参数：

```bash
auth --set-roles <email> <role>[,<role>...]
```

- 使用与正常启动相同的 `AUTH_DATABASE_URL` 连接和已应用的迁移，校验角色名后按邮箱锁定用户并更新角色，写入审计日志，打印用户 ID 和最终角色后退出。
- 邮箱不存在、角色非法时非零退出；不创建用户。
- 该命令只要求数据库配置，不初始化签名密钥、TLS 或 gRPC 监听。它也是管理员全部被误删时的恢复手段，操作权限等同于数据库管理员。

## 数据与契约

### 共享角色类型

在 `payments_shared::platform::authn` 增加 `Role`（或等价常量 + 解析函数），覆盖 `admin`、`reviewer`，负责解析、`as_str` 和规范化排序。`auth`、`transfer`、`admin` 使用它，避免各处手写字符串；JWT 与 protobuf 线上格式不变。

### auth 服务

新增迁移 `000004_admin_roles`：

- 重建 `users.roles` 的 `CHECK` 约束，允许 `{reviewer, admin}`。
- 只授予 `auth_app` 对 `users.roles` 的列级 `UPDATE` 权限，不恢复整表更新权限。
- 新增 `audit_log`，沿用 transfer 的结构：`id`、`at`、`actor`、`action`、`target`、`details jsonb`、`client`、`request_id`、`trace_id`。只授予 `auth_app` `INSERT`，不授予 `SELECT`/`UPDATE`/`DELETE`。
- 角色更新与审计写入在同一事务中完成。`action` 为 `user.roles.set`，`target` 为目标用户 ID，`details` 包含变更前后角色。

新增 proto：

```proto
message AdminUser {
  string id = 1;
  string email = 2;
  repeated string roles = 3;
  google.protobuf.Timestamp created_at = 4;
}

message ListUsersRequest {
  string query = 1;   // 邮箱不区分大小写的子串匹配；空串表示全部
  string cursor = 2;
  int32 limit = 3;    // 默认 20，最大 100
}

message ListUsersResponse {
  repeated AdminUser users = 1;
  string next_cursor = 2;
}

message SetUserRolesRequest {
  string user_id = 1;
  repeated string roles = 2;
}

message SetUserRolesResponse {
  AdminUser user = 1;
}

service AuthService {
  // ...现有 RPC
  rpc ListUsers(ListUsersRequest) returns (ListUsersResponse);
  rpc SetUserRoles(SetUserRolesRequest) returns (SetUserRolesResponse);
}
```

行为：

- `ListUsers`：按 `created_at DESC, id DESC` 排列；`query` 去除首尾空白后做大小写不敏感包含匹配（转义 SQL 通配符）；`limit` 超范围返回字段校验错误；`cursor` 是上一页返回的不透明 keyset 游标（最后一条的 `created_at` + `id`），格式错误返回字段错误；没有下一页时 `next_cursor` 为空。查询结果不含密码哈希。
- `SetUserRoles`：
  - 调用者必须当前在数据库中是 `admin`（先验证 JWT，再查库），否则 403。
  - 目标用户不存在返回 404；`user_id` 非法或角色非法返回 422 字段错误；声称修改自己返回 403。
  - 事务内 `SELECT ... FOR UPDATE` 读取目标行，更新角色并插入审计，返回更新后的 `AdminUser`。
- 新增 RPC 的 mTLS 规则只允许 `admin` 证书；`Login`、`Refresh`、`Logout`、`Me` 同时允许 `gateway` 和 `admin`；其他现有规则不变。新增 RPC 不得落入允许 `gateway` 的前缀规则。

### transfer 服务

新增队列 proto：

```proto
message ReviewTransfer {
  Transfer transfer = 1;
  string user_id = 2;
  repeated string risk_reasons = 3;
  google.protobuf.Timestamp review_requested_at = 4;
}

message ListReviewTransfersRequest {
  string cursor = 1;
  int32 limit = 2;    // 默认 20，最大 100
}

message ListReviewTransfersResponse {
  repeated ReviewTransfer transfers = 1;
  string next_cursor = 2;
}

service TransferService {
  // ...现有 RPC
  rpc ListReviewTransfers(ListReviewTransfersRequest) returns (ListReviewTransfersResponse);
}
```

行为：

- 只返回 `state = 'in_review'` 的转账，按 `updated_at ASC, id ASC` 排序（等待最久的在前）。keyset 游标格式与 auth 一致，但解析和编码在各自服务内完成，不共享线上游标库。
- `risk_reasons` 取该转账最近一条 `decision = 'review'` 的风险决策原因；`review_requested_at` 取该决策时间，取不到时用转账 `updated_at`。不返回无权限的其它内部字段。
- 审核调用者仍必须在 JWT 中有 `reviewer` 角色；批准/拒绝继续使用现有逻辑：`note` 必填，状态不是 `in_review` 返回 409，并写入 `risk_decisions` 和 `audit_log`。
- mTLS 规则：`ApproveTransfer` / `RejectTransfer` 允许 `admin` 和 `ops`；`ListReviewTransfers` 允许 `admin`；`gateway` 现有规则不变。
- 新增迁移 `000007_review_queue_index`，为 `in_review` 队列建立部分索引 `(updated_at, id) WHERE state = 'in_review'`。

## admin 服务

### 监听与配置

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `ADMIN_HTTP_ADDR` | `:8090` | 页面与 `/api`，只在内网暴露 |
| `ADMIN_METRICS_ADDR` | `:9086` | `admin-ops` 探针与指标 |
| `ADMIN_AUTH_ADDR` | `dns:///localhost:9082` | auth gRPC |
| `ADMIN_TRANSFER_ADDR` | `dns:///localhost:9083` | transfer gRPC |
| `ADMIN_AUTH_PUBLIC_KEY_FILE` | 必填 | 校验 access token 的 Ed25519 公钥 |
| `ADMIN_TLS_DIR` | `secrets/tls/admin` | 调用上游的 mTLS 证书目录，证书名为 `admin` |
| `ADMIN_WEB_DIR` | `web/admin/dist` | 前端构建产物目录 |
| `ADMIN_COOKIE_SECURE` | 生产默认 `true`，开发默认 `false` | Cookie 的 `Secure` 属性 |
| `ADMIN_PUBLIC_ORIGIN` | `http://localhost:5173` | 浏览器访问后台的精确来源（scheme + host + port）；生产必须设置为实际 HTTPS 来源 |
| `ADMIN_TRUST_PROXY` | `false` | 仅当为 `true` 时从 `X-Forwarded-For` 取第一个 IP 作为登录限流客户端 IP |
| `ADMIN_LOGIN_LIMIT` | `10` | 每 IP 每分钟登录尝试上限 |

- 生产必须在 admin 前终止 TLS（内网 ingress/反向代理），只允许受控网段访问；admin 自身不暴露公网。
- 来源校验不根据内部 `Host` 或转发头猜测公共地址，而是与 `ADMIN_PUBLIC_ORIGIN` 精确比较。只有部署方显式开启 `ADMIN_TRUST_PROXY` 时才信任 `X-Forwarded-For`；与 gateway 的 `GATEWAY_TRUST_PROXY` 语义一致。
- 客户端 IP 不可信或未开启代理信任时，使用连接套接字地址；因此多用户经 ingress 部署时必须配置 `ADMIN_TRUST_PROXY=true`，否则所有用户共享 ingress IP 的登录额度。
- 新增 `admin-ops` rust-micro web 监听器，提供 `/healthz`、`/readyz`（auth/transfer 连接可用性）和 `/metrics`；沿用现有日志、telemetry、优雅停机模式。
- admin 无状态，不写数据库；不配置 Redis。登录限流为进程内固定窗口（单副本准确，多副本按副本数放宽），由 ingress 再做一层限制。
- `tools/micro-payments-tools` 的 `devca` 已接受任意服务名，开发时生成 `admin` 证书，文档给出命令。

### 会话、Cookie 与 CSRF

浏览器只与 admin 同源通信；admin 转发用户 access token 给 gRPC。

- 登录调用 `AuthService.Login`，验证返回的 access token 角色；无 `admin`/`reviewer` 则调用 `AuthService.Logout` 并返回 403。再用 `AuthService.Me` 取规范邮箱。设置三个 Cookie：
  - `admin_access`：access JWT，`HttpOnly`、`SameSite=Strict`、`Path=/`、生产 `Secure`，浏览器会话 Cookie。
  - `admin_refresh`：refresh token，`HttpOnly`、`SameSite=Strict`、`Path=/api/session`、生产 `Secure`，浏览器会话 Cookie。
  - `admin_csrf`：随机 32 字节 base64url，前端可读，`SameSite=Strict`、`Path=/`、生产 `Secure`。
- 所有写操作要求 `Origin` 精确等于 `ADMIN_PUBLIC_ORIGIN`，缺失或不匹配一律拒绝。带会话的写操作（包括刷新和退出）还要求 `X-CSRF-Token` 请求头等于 `admin_csrf` Cookie（双重提交）；登录本身不要求 CSRF 头，但同样校验 `Origin`。
- `admin_csrf` 在登录时生成，刷新时保持不变，退出或会话清除时一并清除；前端每次从 Cookie 读取后放入请求头。
- access token 过期时，前端收到 401 后调用一次 `POST /api/session/refresh` 再重试；刷新请求在页面内 single-flight，并用 `navigator.locks`（锁名 `payments-admin-refresh`）跨标签页串行化，避免两个标签页同时用旧 refresh token 触发复用保护并撤销整个家族。浏览器不支持 Web Locks 时退化为页面内 single-flight，并在文档记录此限制。
- 退出调用 `AuthService.Logout` 撤销 refresh token 家族并清除 Cookie；上游不可用或 token 已失效时仍清除本地 Cookie 并返回 204。
- gRPC 调用上下文传递 `Authorization: Bearer <access token>`、`x-request-id`、`traceparent` 和合理 deadline；不把 Cookie 或 CSRF token 传下去。
- 角色判断：读接口和界面使用 access token 中的角色；`AuthService` 的 admin RPC 还会查库做最终授权。

### HTTP API

响应和错误格式沿用 `payments_shared::platform::http`：成功为 JSON；失败为 `{"error":{"code","message","request_id","fields"?}}`。上游 `rust_micro::Error` 按 gateway 相同状态码语义映射，内部错误不泄露详情。所有 `/api` 响应 `Cache-Control: no-store`。

| 方法与路径 | 权限 | 请求 | 成功响应 | 调用的 RPC |
| --- | --- | --- | --- | --- |
| `POST /api/session` | 公开（限流） | `{"email","password"}` | 200 `{"user":{id,email,roles}}` + 设置 Cookie | `Login`、`Me` |
| `GET /api/session` | 已登录 | — | 200 `{"user":{id,email,roles}}` | `Me` |
| `POST /api/session/refresh` | refresh Cookie + CSRF | — | 200 `{"user":{id,email,roles}}` + 轮换 Cookie | `Refresh`、`Me` |
| `POST /api/session/logout` | refresh Cookie + CSRF | — | 204，清 Cookie | `Logout` |
| `GET /api/reviews?cursor=&limit=` | `reviewer` | 查询参数 | 200 `{"transfers":[ReviewTransfer...],"next_cursor"}` | `ListReviewTransfers` |
| `POST /api/reviews/{id}/approve` | `reviewer` + CSRF | `{"note"}` | 200 `{"transfer":{...}}` | `ApproveTransfer` |
| `POST /api/reviews/{id}/reject` | `reviewer` + CSRF | `{"note"}` | 200 `{"transfer":{...}}` | `RejectTransfer` |
| `GET /api/users?query=&cursor=&limit=` | `admin` | 查询参数 | 200 `{"users":[AdminUser...],"next_cursor"}` | `ListUsers` |
| `PUT /api/users/{id}/roles` | `admin` + CSRF | `{"roles":["reviewer","admin"]}` | 200 `{"user":{...}}` | `SetUserRoles` |

- `ReviewTransfer` JSON 字段：`id`、`user_id`、`from_wallet_id`、`to_wallet_id`、`amount`、`currency`、`state`、`failure_reason`、`risk_reasons`、`review_requested_at`、`created_at`、`updated_at`。
- `AdminUser` JSON 字段：`id`、`email`、`roles`、`created_at`。
- 未知 JSON 字段、空 body、非法 UUID、空审核原因、未知角色都返回 422 或 400 字段错误；审核冲突返回 409。
- `/api` 外返回前端构建产物：存在的带哈希静态文件直接返回并设置长期不可变缓存；其余非 `/api` GET 返回 `index.html`（`Cache-Control: no-store`），SPA 路由由前端处理。拒绝路径穿越。

### 静态资源与 CORS

- 生产同源：`admin` 服务托管 `ADMIN_WEB_DIR`，无需 CORS 配置。
- 开发：`npm run dev` 启动 Vite，代理 `/api` 到 `http://localhost:8090`，页面来源与代理后请求同源。
- 若未来独立部署前端域名，再引入显式允许来源和 `SameSite` 复核；本设计不提前增加配置。

## 前端 `web/admin`

技术栈：React、TypeScript、Vite、React Router；样式用少量原生 CSS，不引入大型 UI 框架；测试用 Vitest + React Testing Library。

页面与流程：

- `/login`：邮箱和密码表单；提交中禁用；展示 401/403/429/网络错误；成功后按角色跳转。
- 应用外壳：显示当前邮箱、角色和退出按钮；按角色显示“转账审核”（reviewer）和“用户角色”（admin）导航；两者都没有时显示无权限说明。刷新页面先调用 `GET /api/session`。
- `/reviews`：
  - 队列表格显示等待时间、金额和币种、转出/转入钱包、用户 ID、风险原因、转账 ID；空队列有明确提示。
  - 分页使用 `next_cursor` 和游标栈支持上一页/下一页；提供刷新按钮。
  - 批准/拒绝打开确认框，原因必填；提交中禁用重复操作；成功后移除该行并刷新；409 提示转账已被处理并刷新队列。
- `/users`：
  - 邮箱搜索框（防抖）与用户列表：邮箱、角色、创建时间；当前管理员自己的行禁用编辑并说明原因。
  - 编辑角色为 `admin` / `reviewer` 复选框；保存调用 `PUT`；失败展示字段错误；成功后更新该行。
- API 客户端：`credentials: "same-origin"`，从 Cookie 读取 CSRF token 并加请求头；遇到 401 时在页面 single-flight + 跨标签页 `navigator.locks` 下刷新并重试一次；解析统一错误体；403 刷新会话并回到无权限提示。

## 测试与验证

### Rust

- `auth`：
  - 迁移后 `users.roles` 接受两个角色、拒绝未知角色；`auth_app` 只能更新 `roles` 列。
  - `ListUsers` 搜索、排序、分页、非法游标/上限；不含密码哈希。
  - `SetUserRoles` 成功、未知角色、未知用户、修改自己 403、非管理员 403（含撤销管理员后旧 token 立即被拒）、审计记录 actor/前后角色。
  - `--set-roles` 参数路径。
- `transfer`：
  - `ListReviewTransfers` 只返回 `in_review`、按等待时间排序、游标分页、带最近风险原因、角色校验。
  - 现有批准/拒绝审计测试保持通过；新增 mTLS 规则可在授权器单测或 gRPC 测试中覆盖。
- `admin`：
  - 使用内存 transport/registry 的假 `AuthService` / `TransferService` HTTP 测试：登录、无角色拒绝并撤销、刷新轮换、退出、Cookie 属性、Origin/CSRF（含刷新）拒绝、`ADMIN_TRUST_PROXY` 下的客户端 IP 限流、401/403/409/422 映射、审核与用户代理、静态资源与 SPA 回退、路径穿越拒绝。
  - 配置默认值与校验测试。
- 所有验证前运行 `cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`。依赖 PostgreSQL 的测试按现有方式在未设置 `MICRO_PAYMENTS_TEST_DATABASE_URL` 时跳过，并记录实际运行结果。

### 前端

- `npm ci`、`npm run typecheck`、`npm run test`、`npm run build`。
- 组件/客户端测试覆盖：登录错误、401 单次刷新重试与跨标签页刷新锁、按角色渲染导航、审核原因必填与冲突刷新、用户角色保存与字段错误、CSRF 头携带。

### 文档与人工验证

- 更新 `docs/architecture/README.md`（服务表、拓扑、端口、mTLS 授权矩阵、管理员引导流程）、`AGENTS.md`、`services/auth/AGENTS.md`、`services/transfer/AGENTS.md`，新增 `services/admin/AGENTS.md` 和 `web/admin/README.md`。
- 人工验证至少覆盖：用 `devca` 生成证书，迁移 auth/transfer，用 `auth --set-roles` 引导管理员，分别以 admin、reviewer、无角色用户登录；完成一次批准、一次拒绝；授予/撤销角色并确认审计行；确认 admin 端口在未受信网络外不可达。

## 风险与已接受的取舍

- 后台使用 JWT Cookie，需严格 CSP、React 默认转义、无第三方脚本；`admin_access` 仍可能被 XSS 窃取，所以保持短 TTL 和会话 Cookie。
- 撤销 `reviewer` 最长延迟一个 access token 有效期（15 分钟）；撤销 `admin` 对管理接口立即生效。
- admin 服务持有 `admin` 客户端证书，是新的高权限组件；只部署内网、只开放必需的 gRPC 端点和静态资源，日志不记录密码、token、Cookie。
- 登录限流为进程内实现，多副本不共享计数；由 ingress 限流和受控网段补充。经 ingress 部署时必须正确配置 `ADMIN_PUBLIC_ORIGIN` 与 `ADMIN_TRUST_PROXY`，否则写操作全部被拒或登录限流退化为共享 ingress IP。
- 多标签页刷新依赖 Web Locks；不支持它的浏览器只保证同页串行刷新，仍可能在并发标签页下触发 refresh token 复用保护并退出登录。
- 第一版不提供审计查询页面；审计记录由数据库侧按现有方式检查。
- 前端构建产物不是 `cargo build` 的一部分；部署前必须单独执行 `npm ci && npm run build`，文档和验证步骤明确写出。

## 留给实现者决定

- 各服务内部模块、函数和辅助类型的精确命名。
- 游标编码的具体字节格式（只需不透明、有版本或长度防护、损坏时返回字段错误）。
- 前端样式、布局细节、组件拆分和测试替身实现方式。
- 与现有 gateway 重复的少量 HTTP 辅助代码是保留副本还是抽到 `payments-shared`（以不扩大改动面为准）。
- 迁移中重建旧约束的具体 SQL 写法；上线前在有代表性数据上验证 down migration。
