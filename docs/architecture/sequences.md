# 业务时序图

本文用 Mermaid sequence diagram 描述 `micro-payments-rs` 的主要业务场景。所有 `gateway -> service` 以及服务间调用均走 mTLS gRPC；事件通过 PostgreSQL outbox 与 NATS JetStream 传递。

## 1. 认证与访问控制

### 1.1 注册、登录、刷新与登出

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant R as Redis
    participant A as auth
    participant DB as PostgreSQL

    C->>G: POST /v1/auth/register
    G->>R: 公网 IP 令牌桶限流
    G->>A: AuthService.Register mTLS gRPC
    A->>A: 校验邮箱与密码，Argon2id 哈希
    A->>DB: 插入用户（邮箱不区分大小写唯一）
    DB-->>A: user
    A-->>G: RegisterResponse(user)
    G-->>C: 201 Created user

    C->>G: POST /v1/auth/login
    G->>A: AuthService.Login mTLS gRPC
    A->>DB: 按邮箱读取用户
    A->>A: 校验密码，签发 EdDSA access token 与 refresh token family
    A->>DB: 保存 refresh token 哈希与 family
    A-->>G: LoginResponse(tokens)
    G-->>C: 200 OK tokens + Cache-Control: no-store

    C->>G: POST /v1/auth/refresh
    G->>A: AuthService.Refresh mTLS gRPC
    A->>DB: 锁定并校验 refresh token，轮换 family
    A->>DB: 写入新 refresh token，旧 token 标记退休
    A-->>G: RefreshResponse(tokens)
    G-->>C: 200 OK tokens

    C->>G: POST /v1/auth/logout (Authorization + refresh_token)
    G->>G: 本地验证 access token，传递 Authorization metadata
    G->>A: AuthService.Logout mTLS gRPC
    A->>DB: 撤销 refresh token family
    A-->>G: LogoutResponse
    G-->>C: 204 No Content
```

### 1.2 受保护 API 请求鉴权

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant S as 业务服务<br/>(auth/wallet/transfer/webhook)
    participant DB as PostgreSQL

    C->>G: 请求私有路由 + Authorization: Bearer JWT
    G->>G: 用 auth 公钥本地验证签名、issuer、audience、过期与 kid
    alt JWT 无效或过期
        G-->>C: 401 Unauthorized + WWW-Authenticate
    else JWT 有效
        G->>G: 用户级限流，解析并校验 HTTP JSON/查询参数
        G->>S: mTLS gRPC，透传 Authorization、x-request-id、traceparent
        S->>S: mTLS peer 授权 + 本地验证 bearer token 得到用户
        alt 需要特定角色（如 reviewer）
            S->>S: 校验角色，不满足返回 Forbidden
        end
        S->>DB: 按用户范围执行业务与 SQL 事务
        DB-->>S: 结果
        S-->>G: protobuf 响应
        G-->>C: 翻译后的 HTTP JSON/CSV 响应
    end
```

## 2. 钱包业务

### 2.1 开户

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant W as wallet handler
    participant D as wallet domain
    participant DB as PostgreSQL

    C->>G: POST /v1/wallets {currency}
    G->>W: WalletService.CreateWallet mTLS gRPC
    W->>W: 校验 bearer token，解析 owner 与 currency
    W->>D: Service::create_wallet
    D->>DB: 校验 settlement 系统账户存在
    D->>DB: 开启事务并创建钱包账户
    D->>DB: 写入 outbox：wallet.wallet.created.v1
    DB-->>D: commit
    D-->>W: Account
    W-->>G: CreateWalletResponse(wallet)
    G-->>C: 201 Created wallet JSON
```

### 2.2 充值（幂等 + outbox）

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant W as wallet handler
    participant K as Idempotency Store
    participant D as wallet domain/store
    participant DB as PostgreSQL
    participant Redis as Redis

    C->>G: POST /v1/wallets/{id}/deposits<br/>Idempotency-Key: k1
    G->>W: WalletService.Deposit mTLS gRPC
    W->>W: 校验 bearer token，计算 key 指纹
    W->>K: run(key, 事务闭包)
    alt 同 key 已完成且指纹相同
        K-->>W: 已缓存响应 + replayed=true
        W-->>G: DepositResponse + Idempotent-Replayed metadata
        G-->>C: 201 Created + Idempotent-Replayed: true
    else 同 key 指纹不同
        K-->>W: key_reused
        W-->>G: 422 idempotency_key_reused
    else 新请求
        K->>DB: 开启事务并占用 idempotency_keys 记录
        W->>D: Service::deposit_in（同一事务连接）
        D->>D: 校验金额、钱包归属与币种
        D->>DB: 写入 transaction 与平衡条目<br/>(settlement -> wallet)
        D->>DB: 写入 outbox：wallet.deposit.completed.v1
        DB-->>K: commit
        K->>Redis: 缓存已完成响应（可选加速）
        K-->>W: DepositResponse
        W-->>G: DepositResponse
        G-->>C: 201 Created JSON
    end
```

### 2.3 查询余额、流水与对账单

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant W as wallet handler
    participant D as wallet domain/store
    participant DB as PostgreSQL

    C->>G: GET /v1/wallets/{id}/balance
    G->>W: WalletService.GetBalance mTLS gRPC
    W->>W: 校验 bearer token 与 wallet_id
    W->>D: as_user(caller).balance(id)
    D->>DB: 按 owner 可见性查询账户余额
    DB-->>D: AccountBalance
    D-->>W: balance
    W-->>G: GetBalanceResponse(money)
    G-->>C: 200 OK balance JSON

    C->>G: GET /v1/wallets/{id}/entries?cursor=&limit=
    G->>W: WalletService.ListEntries mTLS gRPC
    W->>D: as_user(caller).entries(id, cursor, limit)
    D->>DB: 按时间倒序分页查询 entries 与 next_cursor
    DB-->>D: EntryPage
    D-->>W: EntryPage
    W-->>G: ListEntriesResponse
    G-->>C: 200 OK entries JSON

    C->>G: GET /v1/wallets/{id}/statement.csv?from=&to=
    G->>W: WalletService.GetStatement mTLS gRPC
    W->>D: as_user(caller).statement(id, from, to)
    D->>DB: 查询期间流水并计算逐笔余额
    DB-->>D: StatementLine 列表
    D-->>W: StatementLine 列表
    W-->>G: GetStatementResponse
    G->>G: 转义 CSV 单元格，生成附件响应
    G-->>C: 200 text/csv + Content-Disposition + Cache-Control: no-store
```

### 2.4 FX 报价与兑换

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant W as wallet handler
    participant K as Idempotency Store
    participant D as wallet domain/store
    participant FX as FX rate provider
    participant DB as PostgreSQL

    C->>G: POST /v1/fx/quotes {from,to,sell,buy}
    G->>W: WalletService.Quote mTLS gRPC
    W->>W: 校验 bearer token，解析报价参数
    W->>D: Service::quote(owner, request)
    D->>FX: 解析币种、查询精确汇率
    D->>D: 计算 fee、cost、expires_at 与报价金额
    D->>DB: 插入 fx_quotes 记录
    DB-->>D: FxQuote
    D-->>W: FxQuote
    W-->>G: QuoteResponse(quote)
    G-->>C: 201 Created quote JSON

    C->>G: POST /v1/fx/conversions<br/>Idempotency-Key: k2 {quote_id}
    G->>W: WalletService.Convert mTLS gRPC
    W->>W: 校验 bearer token，计算 key 指纹
    W->>K: run(key, 事务闭包)
    K->>DB: 开启事务并占用 idempotency_keys
    W->>D: Service::convert_in(owner, quote_id)
    D->>DB: lock_quote，校验归属、未使用、未过期
    D->>DB: 按顺序锁定 from/to 钱包，校验余额
    D->>DB: 写入兑换 transaction 与平衡条目<br/>（含 FX 账户与手续费账户）
    D->>DB: 标记 quote 已使用，写入 outbox：wallet.conversion.completed.v1
    DB-->>K: commit
    K-->>W: ConvertResponse(quote) + replayed
    W-->>G: ConvertResponse + Idempotent-Replayed metadata
    G-->>C: 201 Created quote JSON（重放时带 Idempotent-Replayed: true）

    C->>G: GET /v1/fx/conversions?cursor=&limit=
    G->>W: WalletService.ListConversions mTLS gRPC
    W->>W: 校验 bearer token，规范化 cursor / limit
    W->>D: Service::conversions(owner, cursor, limit)
    D->>DB: 按 owner_id 查询已成交 fx_quotes<br/>关联 transactions.created_at，keyset 倒序分页
    DB-->>D: Conversion 行
    D-->>W: ConversionPage(conversions, next_cursor)
    W-->>G: ListConversionsResponse
    G-->>C: 200 OK {conversions, next_cursor}
```

## 3. 转账业务（Transfer Saga）

### 3.1 创建转账与正常 Saga 完成（风险允许）

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant T as transfer handler
    participant TS as transfer service/store
    participant DB as PostgreSQL
    participant HO as wallet HoldService
    participant WDB as wallet DB
    participant O as orchestrator
    participant RK as risk screener

    C->>G: POST /v1/transfers Idempotency-Key: k3<br/>{from,to,amount,currency}
    G->>T: TransferService.CreateTransfer mTLS gRPC
    T->>T: 校验 bearer token
    T->>TS: Service::create(user, k3, request)
    alt 该用户已用相同 key 创建过
        TS->>DB: 查询 transfers(user_id, idempotency_key)
        DB-->>TS: 已存在且参数一致
        TS-->>T: Transfer + was_replayed=true
        T-->>G: CreateTransferResponse + Idempotent-Replayed metadata
        G-->>C: 200 OK + Idempotent-Replayed: true
    else 新转账
        TS->>TS: 校验字段、金额与币种
        TS->>HO: DescribeWallet(from)、DescribeWallet(to) mTLS gRPC
        HO->>WDB: 查询钱包归属、币种、冻结状态
        WDB-->>HO: WalletDetails
        HO-->>TS: 钱包信息
        TS->>DB: 事务插入 pending transfer 与 trace_context
        DB-->>TS: Transfer
        TS->>O: wake()
        TS-->>T: Transfer + was_replayed=false
        T-->>G: CreateTransferResponse
        G-->>C: 202 Accepted transfer JSON

        O->>DB: claim pending transfers（租约）
        O->>RK: screen(transfer)
        RK->>DB: 读取 velocity/风险信号并写 risk_decisions
        RK-->>O: Allow
        O->>HO: Hold(hold_id=transfer.id, from, amount, currency) mTLS gRPC
        HO->>WDB: 幂等占位 hold，冻结 from 钱包资金
        WDB-->>HO: Hold
        HO-->>O: HoldResponse
        O->>DB: advance -> FundsHeld，记录 saga step
        O->>HO: Capture(hold_id=transfer.id, to) mTLS gRPC
        HO->>WDB: 结算 hold，写钱包 transaction/entries
        HO->>WDB: outbox: wallet.transfer.completed.v1
        HO-->>O: CaptureResponse
        O->>DB: advance -> Completed，记录 saga step，outbox: transfer.completed.v1
    end
```

### 3.2 风险要求人工审核与审核结果

```mermaid
sequenceDiagram
    autonumber
    participant O as orchestrator
    participant RK as risk screener
    participant DB as transfer DB
    participant RV as ops/reviewer
    participant TH as transfer handler
    participant TS as transfer service/store
    participant HO as wallet HoldService
    participant WDB as wallet DB

    O->>RK: screen(pending transfer)
    RK-->>O: Review
    O->>DB: 记录 risk_decisions，advance -> InReview，outbox: transfer.review_required.v1
    Note over DB: 设置 review 等待超时；orchestrator 等待审核结果
    O->>DB: 若 InReview 超时，后续 step 将转 Compensating

    alt reviewer 批准
        RV->>TH: ApproveTransfer mTLS gRPC（ops 证书 + reviewer JWT）
        TH->>TH: 校验 reviewer 角色与 note
        TH->>TS: Service::review(id, Verdict{approve:true})
        TS->>DB: 事务 advance -> FundsHeld，插入 decision、step、audit_log
        DB-->>TS: commit
        TS-->>TH: Transfer
        TH-->>RV: ApproveTransferResponse
        TH->>O: wake()
        O->>HO: Capture(hold_id=id, to) mTLS gRPC
        HO->>WDB: 结算 hold、写账本条目与 wallet.transfer.completed.v1 outbox
        HO-->>O: CaptureResponse
        O->>DB: advance -> Completed，outbox: transfer.completed.v1
    else reviewer 拒绝
        RV->>TH: RejectTransfer mTLS gRPC（ops 证书 + reviewer JWT）
        TH->>TS: Service::review(id, Verdict{approve:false})
        TS->>DB: 事务 advance -> Compensating，插入 decision、step、audit_log
        DB-->>TS: commit
        TS-->>TH: Transfer
        TH-->>RV: RejectTransferResponse
        TH->>O: wake()
        O->>HO: Release(hold_id=id) mTLS gRPC
        HO->>WDB: 释放 hold 占位
        WDB-->>HO: ReleaseResponse
        O->>DB: advance -> Reversed，outbox: transfer.failed.v1
    end
```

## 4. 幂等与重试（跨服务）

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant S as wallet/transfer 服务
    participant K as Idempotency Store / 唯一约束
    participant DB as PostgreSQL

    C->>G: 第一次请求 Idempotency-Key: k
    G->>S: gRPC 写请求（透传 key）
    S->>K: 计算指纹并尝试占用 key
    K->>DB: 写入 in_progress 状态（与业务同事务或唯一约束）
    S->>DB: 执行业务事务，提交
    S->>K: 保存响应
    S-->>G: 响应
    G-->>C: 成功响应

    C->>G: 重试相同 key 与相同请求
    G->>S: gRPC 重试
    S->>K: 查询 key + 指纹
    alt 指纹相同且已完成
        K-->>S: 已保存响应，replayed=true
        S-->>G: 保存的响应 + Idempotent-Replayed metadata
        G-->>C: 相同响应 + Idempotent-Replayed: true
    else 指纹不同
        K-->>S: key_reused
        S-->>G: 422 idempotency_key_reused
        G-->>C: 422 idempotency_key_reused
    else 仍在进行中
        K-->>S: in_progress
        S-->>G: 409 request_in_progress
        G-->>C: 409 request_in_progress（稍后重试）
    end
```

## 5. 事件发布与通知

### 5.1 PostgreSQL outbox 到 NATS JetStream

```mermaid
sequenceDiagram
    autonumber
    participant S as 业务服务事务
    participant DB as PostgreSQL outbox
    participant RL as Outbox Relay
    participant JS as NATS JetStream
    participant N as notification/webhook 消费者

    S->>DB: 在同一事务中 INSERT outbox(event_id, subject, payload, trace_context)
    S->>DB: COMMIT
    DB-->>RL: NOTIFY outbox（或定时轮询）
    RL->>DB: SELECT unpublished FKs<br/>ORDER BY seq FOR UPDATE SKIP LOCKED
    loop 按 seq 顺序发布
        RL->>JS: publish subject，Nats-Msg-Id=event_id，携带 traceparent
        JS-->>RL: ack
    end
    RL->>DB: 更新 published_at
    JS-->>N: 按 durable pull consumer 投递事件
    N->>N: 解码 events::Envelope，继续 trace context
```

### 5.2 邮件通知、重试与死信

```mermaid
sequenceDiagram
    autonumber
    participant JS as NATS JetStream
    participant N as notification consumer
    participant NT as Notifier
    participant UC as CachedUsers / AuthRpcUsers
    participant A as auth
    participant DB as notification DB
    participant SMTP as SMTP server

    JS->>N: message（TRANSFER 全事件 / WALLET transfer.completed.v1）
    N->>NT: process(payload)
    NT->>NT: 解码 Envelope，按事件类型 compose Message
    NT->>UC: users.email(user_id)
    alt 缓存命中
        UC-->>NT: email
    else 缓存未命中
        UC->>A: AuthService.GetUser mTLS gRPC
        A-->>UC: user.email
        UC->>UC: 缓存 60 秒
        UC-->>NT: email
    end
    NT->>DB: 尝试 claim notifications 行（sending + 租约）
    alt 已发送过
        DB-->>NT: 无新 claim，幂等跳过
        NT-->>N: Ok
    else 首次或租约过期
        NT->>SMTP: SMTP 发送邮件
        alt 发送成功
            SMTP-->>NT: 250 OK
            NT->>DB: 标记 status = sent
            NT-->>N: Ok
        else 发送失败
            SMTP-->>NT: error
            NT->>DB: 清除租约，返回错误
        end
    end
    alt 处理成功
        N->>JS: ACK
    else 临时错误且未超过最大投递次数
        N->>JS: NAK(delay=backoff)
    else 永久错误或达到最大投递次数
        N->>DB: 写入 dead_letters
        N->>JS: ACK Term
    end
    opt --replay-dead-letters
        NT->>DB: 读取未重放 dead_letters
        NT->>NT: 重新 process，成功则 mark replayed_at
    end
```

## 6. Webhook 扇出、投递与重试

```mermaid
sequenceDiagram
    autonumber
    participant JS as NATS JetStream
    participant F as webhook FanOut
    participant DB as webhook DB
    participant WK as Worker
    participant M as 商户接收端
    participant API as WebhookService

    JS->>F: TRANSFER 事件（durable consumer: webhook）
    F->>F: 解码 Envelope 与 transfer payload
    F->>DB: fan_out：找到匹配事件类型且启用的 endpoints<br/>幂等写入 webhook_deliveries（按 event_id/endpoint）
    alt 扇出成功
        F->>JS: ACK，并 wake worker
    else 不可解码
        F->>JS: ACK Term
    else 临时失败
        F->>JS: NAK(5s)
    end

    WK->>DB: claim_due：领取到期投递与租约
    WK->>WK: 用 endpoint secret 生成 Standard Webhooks 签名头
    WK->>JK: POST endpoint.url（JSON payload）
    M-->>WK: 2xx / 非 2xx / 网络错误
    alt 2xx
        WK->>DB: record_attempt(succeeded)
    else 失败
        WK->>WK: 按 retry schedule 计算下一次延迟（带抖动）
        WK->>DB: record_attempt(pending 或 failed)
    end

    opt 运营/用户重放
        API->>API: WebhookService.ReplayDelivery（JWT + mTLS gateway）
        API->>DB: 重置投递为可重试并 wake worker
    end
```

## 7. 钱包对账与运维接口

### 7.1 Leader 选举、对账任务与 trial balance

```mermaid
sequenceDiagram
    autonumber
    participant W1 as wallet 副本 A
    participant W2 as wallet 副本 B
    participant PG as PostgreSQL
    participant OPS as ops 运维端
    participant H as wallet ops/internal handler

    W1->>PG: 竞争 advisory lock("wallet-jobs")
    W2->>PG: 竞争 advisory lock("wallet-jobs")
    PG-->>W1: 获得锁，成为 leader
    PG-->>W2: 等待/非 leader
    W1->>PG: Runner 按计划时间 claim job_runs（ON CONFLICT DO NOTHING）
    W1->>PG: execute reconcile（trial_balance、unbalanced、overdrawn、holds、outbox_lag）
    PG-->>W1: 对账结果与 discrepancies
    W1->>PG: 更新 job_runs(status, summary, finished_at)
    Note over W1,W2: leader 失联时 PG 释放 advisory lock，另一副本接管

    OPS->>H: GET /internal/trial-balance.csv?date=...<br/>mTLS 客户端证书（允许 ops）
    H->>H: 校验日期参数
    H->>PG: 查询截至该日期各币种借贷余额
    PG-->>H: TrialBalanceRow 列表
    H-->>OPS: 200 text/csv + Cache-Control: no-store
```

### 7.2 探针、指标与诊断端点

```mermaid
sequenceDiagram
    autonumber
    participant OP as 运维/Prometheus
    participant L as service ops 监听器
    participant M as service internal mTLS
    participant DB as PostgreSQL / NATS

    OP->>L: GET /healthz
    L-->>OP: 200 {"status":"ok"} / 503
    OP->>L: GET /readyz
    L->>DB: 检查 postgres / nats 依赖
    DB-->>L: ok / error
    L-->>OP: 200 ready 或 503 unavailable（含 failed 列表）
    OP->>L: GET /metrics
    L-->>OP: Prometheus 文本指标

    OP->>M: mTLS GET /debug/pprof?seconds=...
    M->>M: 校验客户端证书为 ops
    M-->>OP: gzip pprof profile
    OP->>M: mTLS GET /debug/tokio-console
    M-->>OP: tokio-console 地址
```


## 8. 后台管理：会话、转账审核与角色管理

### 8.1 后台登录与 Cookie 会话

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器（React/Vite）
    participant A as admin API
    participant AU as auth gRPC
    participant V as Verifier（auth 公钥）

    B->>A: POST /api/session {email, 密码}
    A->>A: 校验 Origin 与登录限流
    A->>AU: Login
    AU-->>A: access_token, refresh_token
    A->>V: 验证 access token
    alt 无 admin/reviewer 角色
        A->>AU: Logout(refresh_token)
        A-->>B: 403 forbidden
    else 有后台角色
        A->>AU: Me(Authorization)
        AU-->>A: user
        A-->>B: 200 {user} + Set-Cookie admin_access/admin_refresh/admin_csrf
    end
    Note over B,A: 修改请求需 Origin 精确匹配且 X-CSRF-Token == admin_csrf
```

### 8.2 待审核队列与审核动作

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器（reviewer）
    participant A as admin API
    participant T as transfer gRPC
    participant DB as transfer DB

    B->>A: GET /api/reviews?cursor=&limit=
    A->>A: 校验会话与 reviewer 角色
    A->>T: ListReviewTransfers(admin mTLS + bearer token)
    T->>DB: 查询 in_review，按 updated_at ASC, id ASC；关联最近 review 风险原因
    DB-->>T: rows
    T-->>A: ReviewTransfer[]
    A-->>B: 200 {transfers, next_cursor}

    B->>A: POST /api/reviews/{id}/approve {note}
    A->>A: 校验 Origin、CSRF、reviewer 角色、note 非空
    A->>T: ApproveTransfer(admin mTLS + bearer token)
    T->>DB: 事务校验 in_review；advance + decision + step + audit_log
    T-->>A: Transfer(funds_held)
    A-->>B: 200 {transfer}
```

### 8.3 用户角色管理

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器（admin）
    participant A as admin API
    participant AU as auth gRPC
    participant DB as auth DB

    B->>A: PUT /api/users/{id}/roles {roles}
    A->>A: 校验 Origin、CSRF 与 JWT admin 角色
    A->>AU: SetUserRoles(admin mTLS + bearer token)
    AU->>DB: 查调用者当前 roles，必须是 admin；目标必须是他人
    AU->>AU: 校验角色集合 {admin, reviewer} 并规范化
    AU->>DB: 事务 SELECT FOR UPDATE；UPDATE roles；INSERT audit_log
    DB-->>AU: commit
    AU-->>A: AdminUser
    A-->>B: 200 {user}
```

### 8.4 审核详情与审计日志

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器
    participant A as admin API
    participant AU as auth gRPC
    participant T as transfer gRPC
    participant DB as 各服务 DB

    B->>A: GET /api/reviews/{id}
    A->>A: 校验会话与 reviewer 角色
    A->>T: GetReviewTransferDetail(admin mTLS + bearer token)
    T->>DB: 查转账、risk_decisions、transfer_steps
    DB-->>T: rows
    T-->>A: ReviewTransferDetail
    A-->>B: 200 {transfer, risk_decisions, steps}

    B->>A: GET /api/audit?source=auth|transfer&query=&action=&from=&to=&cursor=&limit=
    A->>A: 校验会话与 admin 角色
    alt source=auth
        A->>AU: ListAuditLog(admin mTLS + bearer token)
        AU->>DB: 查调用者当前 admin 角色，按 query/action/时间范围过滤，(at, id) 倒序分页
    else source=transfer
        A->>T: ListAuditLog(admin mTLS + bearer token)
        T->>T: 校验 JWT admin 角色
    end
    DB-->>A: AuditLogEntry[]
    A-->>B: 200 {entries, next_cursor}
```

### 8.5 转账历史查询

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器（reviewer）
    participant A as admin API
    participant T as transfer gRPC
    participant DB as transfer DB

    B->>A: GET /api/transfers?state=&user_id=&cursor=&limit=
    A->>A: 校验会话与 reviewer 角色
    A->>T: ListTransfers(admin mTLS + bearer token)
    T->>DB: 按 state / user_id 过滤，ORDER BY created_at DESC, id DESC 分页
    DB-->>T: transfers, 最近 review 风险原因
    T-->>A: ReviewTransfer[]
    A-->>B: 200 {transfers, next_cursor}
```
