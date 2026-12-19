# 部署说明

本项目提供 Docker Compose 本地完整部署：基础设施、各服务一次性数据库迁移、七个应用服务、mTLS 证书与本地可观测性工具。脚本适用于开发和联调环境；生产环境需替换开发证书、密钥与依赖服务，并遵循文末的生产注意事项。

## 快速开始

前置条件：

- Docker Engine 与 `docker compose` 插件
- Rust 工具链（首次构建 `authkey`/`devca` 以生成密钥和开发证书，镜像内也会编译服务）
- `curl`（脚本等待就绪探针；没有时跳过等待）

```bash
# 一键生成缺失的密钥/证书、构建镜像、执行迁移并启动全部服务
./scripts/deploy.sh up

# 查看状态、日志、停止
./scripts/deploy.sh status
./scripts/deploy.sh logs gateway
./scripts/deploy.sh down

# 等价的 Make 入口
make up
make status
make logs SERVICE=gateway
make down
```

`up` 执行顺序：

1. 运行 `scripts/gen-secrets.sh ensure`：缺失时生成 `secrets/auth_ed25519*.pem` 和各服务 mTLS 证书。
2. 构建 `micro-payments/<service>:<VERSION>` 镜像；`VERSION` 默认取 `git describe --always --dirty`，也可显式设置。Dockerfile 会在 `web` 阶段执行 `web/admin` 的 `npm ci && npm run build`，并把静态资源放入镜像的 `/web/admin/dist`。
3. 启动 PostgreSQL、Redis、NATS JetStream、Mailpit、Jaeger、Prometheus、Grafana。
4. 运行一次性迁移容器：`auth-migrate`、`wallet-migrate`、`transfer-migrate`、`notification-migrate`、`webhook-migrate`。迁移使用各服务的 `*_owner` 角色，应用容器使用权限更小的 `*_app` 角色。
5. 启动服务并等待健康检查；通知服务在 wallet/transfer 建立 JetStream 流后启动，gateway 等待 auth/wallet/transfer/webhook 就绪，admin 等待 auth/transfer 就绪。

只启动某个依赖基础设施：

```bash
docker compose up -d postgres redis nats mailpit jaeger
```

## 访问地址

| 组件 | 地址 | 说明 |
| --- | --- | --- |
| gateway 公网 HTTP | <http://127.0.0.1:8080> | 对外 API；`GATEWAY_PORT` 可覆盖主机端口 |
| gateway ops/metrics | <http://127.0.0.1:9080> | `/healthz`、`/readyz`、`/metrics` |
| admin 后台 | <http://127.0.0.1:8090> | 内部运营/风控页面与 `/api`；`ADMIN_PORT` 可覆盖主机端口 |
| admin ops | <http://127.0.0.1:9086> | `/healthz`、`/readyz`（探测 auth/transfer）、`/metrics` |
| auth ops | <http://127.0.0.1:8082> | 探针、指标 |
| wallet ops | <http://127.0.0.1:8081> | 探针、指标；internal mTLS `:9091` 提供对账报表 |
| transfer ops | <http://127.0.0.1:8083> | 探针、指标 |
| notification ops | <http://127.0.0.1:8084> | 探针、指标 |
| webhook ops | <http://127.0.0.1:8085> | 探针、指标 |
| gRPC（mTLS） | `:9081`/`:9082`/`:9083`/`:9085` | wallet/auth/transfer/webhook，默认只绑定 `127.0.0.1` |
| internal mTLS | `:9091`/`:9092`/`:9093`/`:9095`/`:9088` | wallet/auth/transfer/webhook/gateway；只暴露在 Compose 网络内，不发布到宿主机，调试时可用 `docker compose run` 或临时添加端口映射 |
| Mailpit UI | <http://127.0.0.1:8025> | SMTP `127.0.0.1:1025` |
| Jaeger UI | <http://127.0.0.1:16686> | OTLP/HTTP `:4318` |
| Prometheus | <http://127.0.0.1:9090> | 抓取各服务 ops 端口 |
| Grafana | <http://127.0.0.1:3000> | 匿名管理员，预置 Prometheus/Jaeger 数据源和 Payments 面板 |

就绪检查示例：

```bash
curl -fsS http://127.0.0.1:9080/readyz
curl -fsS http://127.0.0.1:8082/readyz
curl -fsS http://127.0.0.1:8081/readyz
```

## 密钥与证书

本地密钥位于被 `.gitignore` 忽略的 `secrets/` 下：

- `secrets/auth_ed25519.pem`：auth 的 Ed25519 PKCS#8 私钥，只挂载给 auth。
- `secrets/auth_ed25519.pub.pem`：公钥，挂载给 admin、gateway、wallet、transfer、webhook。
- `secrets/tls/<service>/{ca.pem,cert.pem,key.pem}`：由 `devca` 生成的开发 mTLS 证书，服务名包括 `admin`、`auth`、`gateway`、`notification`、`transfer`、`wallet`、`webhook`、`ops`。

```bash
make secrets      # 只补齐缺失的文件
make keys         # 生成缺失的 auth 签名密钥对
make certs        # 重新生成开发 CA 与全部服务证书，之后需要重启服务
```

`scripts/gen-secrets.sh` 将文件权限设为容器内非 root 用户可读、但 `secrets/` 根目录保持 `0700`。这是因为 Compose 以 bind mount 方式挂载密钥，镜像默认以 distroless 的 `nonroot` 运行。**这些是开发凭据，不能用于生产。**

## 数据库与迁移

PostgreSQL 首次创建数据卷时，`deploy/postgres` 下的 SQL 会创建：

- 五个数据库：`auth`、`wallet`、`transfer`、`notification`、`webhook`
- 每个库一对角色：`<service>_owner`（迁移）和 `<service>_app`（应用只读写数据）
- `pg_stat_statements` 扩展支持

服务启动时通过 `--migrate` 运行自己的 `services/<service>/db/migrations`。镜像内的 `auth`、`wallet`、`transfer`、`notification`、`webhook` 都支持该参数；`gateway` 与 `admin` 无数据库，因此没有迁移容器。

对单个服务重新执行迁移：

```bash
./scripts/deploy.sh migrate wallet
# 也可一次指定多个（gateway/admin 会被跳过）：
./scripts/deploy.sh migrate auth transfer
```

`deploy/postgres` 初始化脚本只在数据卷为空时执行。需要完全重建本地数据（会删除所有本地数据）：

```bash
docker compose --profile app down -v
```

## 环境变量与端口覆盖

把 `.env.example` 复制为 `.env` 可覆盖常用配置；Compose 会自动读取 `.env`。主要变量：

- `VERSION`：镜像标签，默认 `git describe`。
- `INTERNAL_BIND`：内部/依赖/可观测性端口的绑定地址，默认 `127.0.0.1`；需要局域网访问时改为 `0.0.0.0`。
- `GATEWAY_PORT`：公网 HTTP 主机端口，默认 `8080`。
- `ADMIN_PORT`、`ADMIN_BIND`：admin 后台主机端口与绑定地址，默认 `8090` / `127.0.0.1`；`ADMIN_PUBLIC_ORIGIN` 必须与浏览器访问来源一致（默认 `http://127.0.0.1:8090`）。
- `POSTGRES_PORT`、`REDIS_PORT`、`NATS_PORT`、`MAILPIT_*_PORT`、`JAEGER_*_PORT`、`PROMETHEUS_PORT`、`GRAFANA_PORT`：依赖和 UI 主机端口。
- `APP_ENV`、`LOG_LEVEL`、`LOG_FORMAT`：运行环境与日志。
- `GATEWAY_IP_LIMIT`、`GATEWAY_USER_LIMIT`、`WALLET_RECONCILE_EVERY`、`TRANSFER_RISK_MAX_COUNT`、`WEBHOOK_RETRY_SCHEDULE`：限流、对账频率、风控与 webhook 重试。

不重新构建镜像启动/重启：

```bash
NO_BUILD=1 ./scripts/deploy.sh up
./scripts/deploy.sh restart
```

只构建镜像：

```bash
make images VERSION=dev
```

## 服务发现与网络

Compose 内所有服务通过 `MICRO_REGISTRY=nats` 和 `MICRO_REGISTRY_ADDRESS=nats://nats:4222` 注册/发现服务；gateway、transfer 与 admin 仍使用显式的 `*_ADDR` 地址回退（`dns:///wallet:9081`、`ADMIN_AUTH_ADDR` 等）。notification 通过 NATS registry 解析 auth 的 gRPC 地址，因此依赖顺序中包含 auth 就绪。

内部 gRPC 和 internal 端口使用 mTLS，并按对端证书名称做端点授权：

- gateway 可调用 auth/wallet/transfer/webhook。
- transfer 可调用 wallet 的 `HoldService`。
- notification 仅可调用 auth 的 `AuthService.GetUser`。
- admin 可调用 auth 的 `Login`/`Refresh`/`Logout`/`Me`/`ListUsers`/`SetUserRoles` 以及 transfer 的 `ListReviewTransfers`/`ApproveTransfer`/`RejectTransfer`。
- `ops` 证书可访问内部审核与 debug/内部报表接口。

部署后，通过 gateway 注册账号，再用一次性 auth 容器授予首个管理员角色：

```bash
docker compose --profile app run --rm --no-deps auth \
  --set-roles admin@example.com admin
```

然后用浏览器打开 <http://127.0.0.1:8090> 登录后台。生产环境应让 admin 位于内网入口后终止 TLS，设置 `ADMIN_PUBLIC_ORIGIN=https://...`、`ADMIN_COOKIE_SECURE=true`、`ADMIN_TRUST_PROXY=true`（如果入口转发 `X-Forwarded-For`）。

webhook 容器通过 `extra_hosts` 增加了 `host.docker.internal:host-gateway`，便于本地联调时回调宿主机上的接收端。例如用 `WEBHOOK_SECRET=<endpoint secret> WEBHOOK_RECEIVER_ADDR=:8090 ./target/release/webhook-receiver` 启动接收端，并把 endpoint URL 设为 `http://host.docker.internal:8090/webhooks`。

## 生产部署注意事项

- **不要使用本地 `devca` 证书或仓库内生成的签名密钥**；由密钥管理系统/集群 Secret 提供，并以只读方式挂载（Kubernetes 中可用 `defaultMode: 0440` 与合适的 `fsGroup`）。
- **当前 FX 汇率仅内置开发数据**：`APP_ENV=production` 时 wallet/transfer 会返回 `DevRatesInProduction`，接入真实报价提供方之前使用 `development` 环境。
- 将 PostgreSQL/Redis/NATS 替换为高可用托管服务，启用 TLS/认证、备份与最小权限账号；生产环境不要暴露这些端口。
- `MICRO_REGISTRY` 可以继续使用 NATS（配置 `MICRO_REGISTRY_ADDRESS`），或改用已启用的其他 registry 驱动；如不使用注册中心，需为 notification 增加 auth 的固定地址配置。
- 将 `NOTIFICATION_SMTP_ADDR` 指向真实 SMTP 服务，关闭 Mailpit/Grafana 匿名访问，并对 `/metrics`、internal 端口实施网络隔离。
- 每个副本无状态；迁移在发布新版本前作为一次性任务执行，保留 `*_owner`/`*_app` 角色分离。
