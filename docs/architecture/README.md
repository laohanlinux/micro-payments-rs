# 架构说明

`micro-payments-rs` 是一个基于 [`rust-micro`](https://docs.rs/rust-micro) 的支付服务集合。系统采用多 crate workspace：对公网只有 gateway 暴露 HTTP API，内部运营和风控通过 `admin` 服务提供的同源后台页面使用管理接口；服务之间通过 mTLS gRPC 通信，异步领域事件通过 PostgreSQL outbox 与 NATS JetStream 传递。

![服务拓扑](service-topology.svg)

## 设计原则

- **网关只做协议翻译**：`gateway` 负责公网 HTTP JSON/CSV 与内部 gRPC protobuf 之间的转换、JWT 校验、限流、CORS、超时和请求体限制；资金与业务规则全部留在各服务。
- **服务边界清晰**：每个服务是一个独立 crate，拥有自己的 `domain`、`dao`、`handler`、`db/migrations` 和监听器。
- **契约集中、实现分散**：`.proto` 契约、跨语言币种精度契约和共享平台代码集中维护；服务业务域不进入共享 crate。
- **同步与异步解耦**：资金变更在同一 PostgreSQL 事务中写入业务表和 outbox，随后由 outbox relay 发布到 JetStream，消费者至少一次接收并自行保证幂等。
- **零信任内部调用**：内部 gRPC 和 ops/internal 接口均使用 mTLS；gRPC 服务按调用方证书名称做端点级授权。
- **可重试与幂等**：资金类写操作要求 `Idempotency-Key`；事件以 `event_id` 去重；数据库事务针对序列化失败/死锁重试。

## 工作区结构

| 路径 | 职责 |
| --- | --- |
| `crates/payments-shared` | 共享平台与契约：proto 生成、事件契约与 JSON codec、money 类型、迁移运行器、HTTP/mTLS/telemetry/metrics/outbox 等基础设施、共享集成测试 |
| `contracts` | 跨语言共享契约：`currencies.json` 是币种最小单位精度的唯一来源，被 Rust、Admin 前端和 Flutter 共用 |
| `services/gateway` | 公网 HTTP 入口：鉴权、限流、CORS、超时、请求体限制以及到各服务 gRPC 客户端的翻译 |
| `services/admin` | 内部后台 API 与前端静态托管：Cookie 会话、Origin/CSRF、登录限流、按角色转发到 auth/transfer 的审核、转账历史、角色与审计查询；无数据库 |
| `web/admin` | React + TypeScript + Vite 后台前端：登录、转账审核（含详情与历史）、转账记录、用户角色管理、审计日志 |
| `services/auth` | 用户注册/登录、Argon2id 密码哈希、访问令牌与 refresh token 轮换、`AuthService.GetUser`、后台用户/角色管理与审计 |
| `services/wallet` | 钱包、双层账本、充值、转账、hold/capture/release、流水与对账单、FX 报价与兑换、账本核对任务 |
| `services/transfer` | 转账 saga、风控与限额、人工审核队列与审核动作、钱包 hold 调用、事件发布 |
| `services/webhook` | Webhook endpoint 管理、从转账事件扇出投递记录、重试与签名、投递重放 |
| `services/notification` | 消费转账与钱包事件、查询用户邮箱、SMTP 发信、重试/死信与重放 |
| `tools/micro-payments-tools` | 开发与运维工具：`devca`、`eventlog`、`webhook-receiver`、`chaos` |

## 运行拓扑

```mermaid
flowchart LR
    Client[客户端 / 商户应用] -->|HTTPS JSON / CSV| Gateway[gateway]
    Gateway -->|mTLS gRPC| Auth[auth]
    Gateway -->|mTLS gRPC| Wallet[wallet]
    Gateway -->|mTLS gRPC| Transfer[transfer]
    Gateway -->|mTLS gRPC| Webhook[webhook]
    Browser[运营/风控浏览器] -->|HTTPS 页面与 /api| Admin[admin]
    Admin -->|mTLS gRPC admin 证书| Auth
    Admin -->|mTLS gRPC admin 证书| Transfer
    Transfer -->|mTLS gRPC HoldService| Wallet
    Notification -->|mTLS gRPC GetUser| Auth
    Wallet -->|outbox relay| NATS[(NATS JetStream)]
    Transfer -->|outbox relay| NATS
    NATS -->|transfer.events.>| Notification
    NATS -->|wallet.events.>| Notification
    NATS -->|transfer.events.>| Webhook
```

### 监听端口与配置

默认值来自各服务的 `config.rs`，均可用环境变量覆盖：

| 服务 | gRPC | 公网 HTTP | ops/metrics HTTP | internal mTLS | 说明 |
| --- | --- | --- | --- | --- | --- |
| `gateway` | — | `:8080` | `:9080` | `:9088` | 公网 API；ops 与 internal 暴露探针、指标、debug |
| `admin` | — | — | `:9086` | — | 内部页面与 `/api` 监听 `:8090`；探针/指标为 `admin-ops` |
| `auth` | `:9082` | — | `:8082` | `:9092` | `AuthService` |
| `wallet` | `:9081` | — | `:8081` | `:9091` | `WalletService`、`HoldService`；internal 上提供需 `ops` 证书的 trial-balance CSV |
| `transfer` | `:9083` | — | `:8083` | `:9093` | `TransferService` |
| `webhook` | `:9085` | — | `:8085` | `:9095` | `WebhookService` |
| `notification` | — | — | `:8084` | — | 事件消费者；探针/指标监听器注册为 `notification` |

> ops HTTP 端口以各服务 `*_HTTP_ADDR` 默认值为准：`auth :8082`、`wallet :8081`、`transfer :8083`、`webhook :8085`、`notification :8084`、`gateway` 使用 `GATEWAY_METRICS_ADDR :9080`、`admin` 使用 `ADMIN_METRICS_ADDR :9086`。`admin :8090` 只在内网暴露，前面由反向代理终止 TLS，并需配置 `ADMIN_PUBLIC_ORIGIN` 与受信代理。

## 服务契约与安全

### gRPC 契约

所有 RPC 契约位于 `crates/payments-shared/proto/`，由 `micro-build` 在构建时生成 prost 消息、服务 trait、handler 注册函数和 typed client：

| Proto | 服务 | 主要 RPC |
| --- | --- | --- |
| `common/v1/result.proto` | 所有 RPC 响应 | `Result { err_code, message, fields }`，字段号 `100` |
| `auth/v1/auth.proto` | `AuthService` | `Register`、`Login`、`Refresh`、`Logout`、`Me`、`GetUser`、`ListUsers`、`SetUserRoles`、`ListAuditLog` |
| `wallet/v1/wallet.proto` | `WalletService` | `CreateWallet`、`GetWallet`、`GetBalance`、`Deposit`、`Transfer`、`ListEntries`、`GetStatement`、`Quote`、`Convert` |
| `wallet/v1/wallet.proto` | `HoldService` | `Hold`、`Capture`、`Release`、`DescribeWallet` |
| `transfer/v1/transfer.proto` | `TransferService` | `CreateTransfer`、`GetTransfer`、`ApproveTransfer`、`RejectTransfer`、`ListReviewTransfers`、`ListTransfers`、`GetReviewTransferDetail`、`ListAuditLog` |
| `webhook/v1/webhook.proto` | `WebhookService` | `CreateEndpoint`、`ListEndpoints`、`DeleteEndpoint`、`ListDeliveries`、`ReplayDelivery` |
| `events/v1/events.proto` | 事件消息 | `EventMetadata`、`Transfer`、`Wallet`、`Deposit`、`WalletTransfer`、`Conversion` |

### RPC 错误信封

跨服务 RPC 的预期 4xx 错误放在响应体的 `common.v1.Result` 中：`err_code` 是 `int32` 公共业务错误码（`HTTP status * 100 + subcode`），`message` 保存面向调用方的具体错误信息，`fields` 保存逐字段校验文案。每个响应消息都用字段号 `100` 携带可选的 `result`；未设置表示成功。

5xx、内部错误、传输错误和框架错误继续使用 rust-micro 的 `Micro-Error`。这样正常的业务拒绝不会把节点标记为不健康，也避免前门通过匹配错误文案猜测业务码。`payments_shared::platform::rpc` 提供共享的 `HasResult`、服务端 `finish` 和客户端 `check`；`platform::errors::ErrorCode` 统一枚举内置公共业务错误、默认消息和 HTTP 状态推导。详细决策见 [`docs/adr/0001-rpc-result-envelope.md`](../adr/0001-rpc-result-envelope.md)。

### 币种精度契约

`contracts/currencies.json` 是币种到最小单位指数的唯一来源：`JPY=0`、
`USD/EUR/GBP=2`、`KWD=3`。

- `payments-shared` 在编译期内嵌该文件，`Currency::minor_exponent` 与
  `money::{format, format_minor_units}` 供 notification、gateway 和 wallet
  的邮件与 CSV 报表共用。
- `web/admin/src/format.ts` 直接导入该 JSON，以整数和字符串运算格式化金额，
  不再假设固定两位小数或使用浮点除法。
- `mobile` 通过 `mobile/tool/generate_currency_contract.dart` 生成 Dart
  常量；测试校验生成结果与 JSON 一致。
- 未收录币种不会静默按两位小数处理；新增币种先修改契约，再重新生成移动端
  常量。详细决策见 [`docs/adr/0002-currency-precision-contract.md`](../adr/0002-currency-precision-contract.md)。

### mTLS 与授权矩阵

服务间 gRPC 使用 mTLS；`platform::mtls::grpc_authorizer` 根据客户端证书中的服务名和端点规则授权，完整端点规则优先于服务前缀规则。

| 服务 | 客户端证书 | 允许范围 |
| --- | --- | --- |
| `auth` | `gateway` | 公网 auth RPC（不含 `GetUser`、`ListUsers`、`SetUserRoles`） |
| `auth` | `admin` | `Login`、`Refresh`、`Logout`、`Me`、`ListUsers`、`SetUserRoles`、`ListAuditLog` |
| `auth` | `notification` | 仅 `AuthService.GetUser` |
| `transfer` | `admin` | `ListReviewTransfers`、`ListTransfers`、`GetReviewTransferDetail`、`ListAuditLog`、`ApproveTransfer`、`RejectTransfer` |
| `wallet` | `gateway` | `WalletService.*` |
| `wallet` | `transfer` | `HoldService.*` |
| `transfer` | `gateway` | `TransferService.*`（不含 review 方法所需权限） |
| `transfer` | `ops` | 仅 `ApproveTransfer` / `RejectTransfer` |
| `webhook` | `gateway` | `WebhookService.*` |

部分内部操作还会校验 bearer token 与角色：转账审核、详情与历史查询要求 `reviewer` 角色，`ListAuditLog` 要求 `admin` 角色；`auth` 的用户角色管理与审计查询 RPC 每次查库确认调用者当前仍是 `admin`，且禁止管理员修改自己的角色。`admin` 服务在本地校验 JWT 后转发用户 access token，并额外强制浏览器会话的 `Origin` / `X-CSRF-Token` 约束。公网请求由 `gateway` 使用 auth 的公钥在本地校验 JWT，验证失败返回 `WWW-Authenticate` 与 Unauthorized JSON。

### Gateway 翻译边界

- 路由：`/v1/auth/*`、`/v1/wallets/*`、`/v1/transfers/*`、`/v1/webhooks/*`、`/v1/fx/*`。
- 状态码、`Location`、`Cache-Control: no-store`、`WWW-Authenticate`、CSV 响应头与 `Idempotent-Replayed` 等 HTTP 细节由 gateway 保持。
- gRPC 响应中的 `Result` 和 `Micro-Error` 由共享 `platform::rpc::check` 转成 `AppError`，gateway 再按统一注册表映射为公开 HTTP 状态码与错误码；不再匹配错误文案。
- 请求上下文（`x-request-id`、`traceparent`、调用方身份）通过 gRPC context/metadata 透传到下游。

业务场景的详细 Mermaid 时序图见 [`sequences.md`](sequences.md)。

## 核心流程

### 同步资金流程

1. 客户端携带 `Authorization` 请求 gateway。
2. gateway 校验 JWT、应用 IP/用户限流、解析并校验 JSON/查询参数，再调用对应服务 gRPC。
3. 服务在 `handler` 中解析 protobuf 请求并调用 `domain`；`domain` 通过 `dao` 在 PostgreSQL 事务中完成业务写入。
4. 需要异步通知的变更在同一事务中写入 outbox 表；事务提交后由 outbox relay 发布到 JetStream。
5. 结果通过 protobuf 返回 gateway，再翻译成既有的 HTTP JSON/CSV 响应。

### 转账 Saga 与钱包 Hold

`transfer` 在创建转账时执行校验、幂等键检查和钱包预检，只写入 `pending` 记录。异步 saga orchestrator 领取到期记录后，按单张状态转移表（`TRANSITIONS`）推进 `hold`/`capture`/`release`，通过 `HoldService` 在 `wallet` 中冻结、结算或释放资金，同时记录 saga steps、风险决策和审计日志；最终通过 outbox 发布 `transfer.completed.v1`、`transfer.failed.v1` 或 `transfer.review_required.v1`。审核接口可由 `admin` 或 `ops` 证书访问，要求 reviewer token。

### 后台管理：转账审核与用户角色

- `admin` 用浏览器 Cookie 保存 access/refresh token（HttpOnly、SameSite=Strict），CSRF 用 `admin_csrf` + `X-CSRF-Token` 双重提交；所有修改请求校验精确 `ADMIN_PUBLIC_ORIGIN`。
- 登录调用 `AuthService.Login` 后校验角色；没有 `admin`/`reviewer` 的账号会立即调用 `Logout` 撤销新签发的 refresh token 家族。access token 过期时前端在单页 single-flight + `navigator.locks` 跨标签页串行化下调用 `/api/session/refresh`；不支持 Web Locks 的浏览器退化为页面内 single-flight，多标签页同时刷新可能因复用保护需要重新登录。本地证书用 `cargo run -p micro-payments-tools --bin devca -- admin` 生成。
- 转账审核：`reviewer` 通过 `GET /api/reviews` 获取 `in_review` 队列（最早等待优先、带最近风险原因），`GET /api/reviews/{id}` 查看转账详情、风险决策历史与 saga 步骤，用 `ApproveTransfer` / `RejectTransfer` 提交必填原因；审核事务继续写 `risk_decisions` 和 `audit_log`。
- 转账历史：`reviewer` 通过 `GET /api/transfers?state=&user_id=&cursor=&limit=` 按状态和用户 ID 筛选全部转账，按创建时间倒序分页，并复用详情接口查看风险决策与执行步骤。
- 用户角色：`admin` 通过 `GET /api/users` 按邮箱与角色（`admin` / `reviewer` / `none`）搜索/分页用户，`PUT /api/users/{id}/roles` 替换角色。`auth` 校验角色集合、禁止自改、在事务内 `FOR UPDATE` 更新并写入 `audit_log`（前后角色、操作者、请求上下文）。
- 审计日志：`admin` 通过 `GET /api/audit?source=auth|transfer` 分页读取两个服务的 `audit_log`（最新在前，可按操作者/动作/目标子串搜索，并按动作精确筛选及 `from`/`to` 时间范围过滤）。两个服务仅授予各自应用角色只读 `SELECT` 权限，审计行仍只追加。
- 首个管理员通过 `auth --set-roles <email> admin` 引导；该命令只要求 `AUTH_DATABASE_URL`，不启动服务。

### 事件与 Outbox

- 服务把事件写入本服务的 `outbox` 表（`payload` 为 JSON，`trace_context` 保存 trace 上下文）。
- `payments_shared::platform::outbox::Relay` 按 `seq` 顺序批量发布，发布后标记 `published_at`，并定期清理历史记录。
- JetStream 流：
  - `TRANSFER`：subject `transfer.events.>`，事件类型包括 `transfer.completed.v1`、`transfer.failed.v1`、`transfer.review_required.v1`
  - `WALLET`：subject `wallet.events.>`，事件类型包括 `wallet.wallet.created.v1`、`wallet.deposit.completed.v1`、`wallet.transfer.completed.v1`、`wallet.conversion.completed.v1`
- 事件 JSON wire 字段为 `id`（UUIDv7）、`type`、`aggregate_id`、`occurred_at`、`data`；字段 schema 由 `proto/events/v1/events.proto` 定义，`payments_shared::events::codec` 负责保持与现有 NATS/outbox JSON 格式兼容（snake_case、RFC3339 时间、字符串化的 UUID/Currency/Rate、省略空 `failure_reason`）。
- 消费者以至少一次语义处理，使用 `event_id` 幂等；失败按策略重试或进入 dead letters。

### Notification

`notification` 为 `TRANSFER` 流（`transfer.events.>`）和 `WALLET` 流（`wallet.transfer.completed.v1`）创建 durable pull consumer：

- 事件按类型生成邮件内容，通过 `AuthService.GetUser` 查询收件人邮箱（带 60 秒缓存）。
- `notifications` 表记录投递状态与租约，同一事件只发送一次。
- 临时错误重试，永久错误或超过最大投递次数进入 dead letters；`--replay-dead-letters` 可重放。

### Webhook

`webhook` 消费 `transfer.events.>`，按 endpoint 的订阅事件类型和启用状态扇出到 `webhook_deliveries`。投递 worker 以重试计划执行回调，使用 Standard Webhooks 风格的 HMAC 签名，记录每次尝试并在成功/最终失败后更新状态；`WebhookService.ReplayDelivery` 支持重放。

### 钱包任务与对账

`wallet` 通过 PostgreSQL 事务内计费/记账完成充值、转账、hold 结算和 FX 兑换；每日对账任务（`reconcile_job`）通过 PostgreSQL advisory lock 做 leader election，仅 leader 副本执行并记录到 `job_runs`。`wallet-ops`/internal mTLS 上提供 trial-balance CSV 只读报表。

## 代码分层

每个业务服务遵循相同的 crate 结构：

```text
services/<name>/
  db/migrations/          # 服务自有的 forward-only SQL 迁移
  src/
    handler/              # gRPC 服务 trait 实现、请求上下文、响应 metadata
    domain/               # 业务规则、状态机、事务编排
    dao/                  # 实体结构、SQL 查询与写入
    server.rs             # 构建 rust-micro gRPC 服务与 ops listener
    lib.rs                # 导出模块、MIGRATIONS、常量
    main.rs               # 读取配置、连接依赖、运行生命周期
    config.rs             # 环境变量解析与校验
```

- `gateway` 没有业务 `domain/dao`：按上游服务拆分为 `auth.rs`、`wallet.rs`、`transfer.rs`、`webhook.rs` 翻译模块，`router.rs` 负责路由与中间件。
- `admin` 同样没有业务 `domain/dao` 或数据库：`session.rs` 负责 Cookie/CSRF/会话，`reviews.rs`、`transfers.rs`、`users.rs` 与 `audit.rs` 只做 HTTP 到 gRPC 的翻译，`static_files.rs` 同源托管 `web/admin/dist` 并拒绝路径穿越。
- `notification` 没有对外 RPC service，因此没有 `handler/` 层；`domain` 包含消息生成、用户缓存/认证 RPC、SMTP、notifier 与 JetStream 消费。
- `payments-shared` 只保留跨服务共享内容：平台基础设施、proto 契约、事件契约/codec、money 类型、迁移运行器与共享测试；不包含任何服务的业务规则。

## 数据与迁移

- 每个有状态服务拥有独立 PostgreSQL schema/database 访问配置。
- 各服务在 `services/<name>/db/migrations` 维护自己的 `*.up.sql` / `*.down.sql`，由服务 `lib.rs` 中的 `MIGRATIONS` 通过 `include_str!` 嵌入。
- `payments-shared::db::migrations` 只提供通用迁移运行器，保持 golang-migrate 的 `schema_migrations` 版本/脏标记语义，并通过 PostgreSQL advisory lock 防止并发迁移。
- Redis 用于 gateway 限流、幂等响应缓存及 transfer velocity 等需要低延迟共享状态的场景；Redis 不可用时按各功能设计降级。
- PostgreSQL 事务对序列化失败/死锁做有限次数重试。

## 可观测性与运行保障

- **请求追踪**：`x-request-id` 与 W3C `traceparent` 经中间件/ gRPC metadata 透传；异步事件在 outbox 中保存 trace context，消费者继续同一链路。支持 OTLP/HTTP JSON span 导出。
- **指标**：`/metrics` 暴露请求计数、延迟、Postgres 连接池、outbox、job、dead letters 等指标；Prometheus 文本格式。
- **探针**：`/healthz`、`/readyz` 检查服务与依赖（PostgreSQL/NATS），支持 drain。
- **诊断**：ops/internal 监听器提供 debug/profiling（pprof CPU profile、tokio-console task trace），通过 `ops` 证书的 mTLS 限制访问。
- **生命周期**：各服务支持优雅停机、停止新请求并等待在途请求；`--migrate` 运行迁移，`--healthcheck` 检查健康。

## 测试与验证

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd web/admin && npm ci && npm run typecheck && npm run test && npm run build
```

完整集成测试需要可丢弃的 PostgreSQL、启用 JetStream 的 NATS 和 Redis，并设置：

```bash
MICRO_PAYMENTS_TEST_DATABASE_URL=postgres://...
MICRO_PAYMENTS_TEST_NATS_URL=nats://...
MICRO_PAYMENTS_TEST_REDIS_URL=redis://...
```

未设置这些环境变量时，依赖外部服务的测试会跳过，其余单元/契约测试仍会执行。运行中的服务可通过 `micro describe <service> --json` 查看注册信息，拓扑图见 [`service-topology.svg`](service-topology.svg)。本地完整容器部署见 [`deployment.md`](../deployment.md)。
