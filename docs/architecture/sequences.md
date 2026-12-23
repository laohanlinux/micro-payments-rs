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
    G->>W: WalletService.Deposit mTLS gRPC<br/>请求体字段 idempotency_key=k1
    W->>W: 校验 bearer token；key 1–255 字符<br/>按 method + protobuf 请求体算 SHA-256 指纹
    W->>K: run(scope=caller, key=k1, fingerprint)
    alt 同 key 已完成且指纹相同（Redis 或 Postgres）
        K-->>W: 保存的响应 + replayed=true
        W-->>G: DepositResponse + response metadata<br/>Idempotent-Replayed: true
        G-->>C: 201 Created + Idempotent-Replayed: true
    else 同 key 但指纹不同
        K-->>W: key_reused
        W-->>G: 422 idempotency_key_reused
        G-->>C: 422 idempotency_key_reused
    else 同 key 仍在进行中且租约未过期
        K-->>W: in_progress
        W-->>G: 409 request_in_progress
        G-->>C: 409 request_in_progress（稍后重试）
    else 新请求
        K->>DB: claim：INSERT idempotency_keys(in_progress)<br/>ON CONFLICT (scope, key) DO NOTHING
        W->>D: as_user(caller).deposit_in(...)（同一事务）
        D->>D: 校验金额、币种；钱包必须是调用者所有<br/>（非本人钱包 → 404 wallet not found）
        D->>DB: 锁钱包、复查 frozen；写入 transaction 与平衡条目<br/>(settlement -> wallet)
        D->>DB: 写入 outbox：wallet.deposit.completed.v1<br/>同事务更新 idempotency_keys(completed, 响应)
        DB-->>K: commit
        K->>Redis: 缓存已完成响应（可选加速）
        W-->>G: DepositResponse
        G-->>C: 201 Created JSON
    end
    Note over K,DB: 失败请求会删除 in_progress key 允许重试；<br/>idempotency_keys 24h 过期，Redis 缓存 1h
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
    D->>DB: 按 entry id 倒序（最新在前）keyset 分页<br/>cursor 为 base64(id)，返回 next_cursor
    DB-->>D: EntryPage
    D-->>W: EntryPage
    W-->>G: ListEntriesResponse
    G-->>C: 200 OK entries JSON

    C->>G: GET /v1/wallets/{id}/statement.csv?from=&to=
    G->>W: WalletService.GetStatement mTLS gRPC
    W->>W: 校验 UTC 日期区间与至多 12 个月跨度
    W->>D: as_user(caller).statement(id, from, to)
    D->>DB: REPEATABLE READ READ ONLY：先查 from 前余额<br/>再按 (created_at, id) 分页读取 [from, to+1d) 并累计余额
    DB-->>D: StatementLine 列表
    D-->>W: StatementLine 列表
    W-->>G: GetStatementResponse
    G->>G: 转义 CSV 公式前缀，生成附件响应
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
    G->>W: WalletService.Convert mTLS gRPC<br/>请求体字段 idempotency_key=k2
    W->>W: 校验 bearer token，计算 key 指纹
    W->>K: run(key, 事务闭包)
    K->>DB: 开启事务并占用 idempotency_keys
    W->>D: Service::convert_in(owner, quote_id)
    D->>DB: lock_quote，校验归属、未使用、未过期
    D->>DB: own_wallet 校验归属/币种/冻结；按序 FOR UPDATE 锁 from/to
    D->>DB: 校验余额 >= sell_amount + fee<br/>写入兑换 transaction 与平衡条目（FX/手续费账户）
    D->>DB: 标记 quote.transaction_id；同事务完成幂等 key<br/>写入 outbox：wallet.conversion.completed.v1
    DB-->>K: commit
    K-->>W: ConvertResponse(quote) + replayed
    W-->>G: ConvertResponse + Idempotent-Replayed metadata（仅重放）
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

### 2.5 Hold / Capture / Release（托管与幂等重试）

`HoldService` 只接受 `transfer` 的 mTLS 客户端；`saga` 始终以 `transfer.id` 作为 `hold_id`，因此同一传输的重试必须返回同一个 hold，而不是重复动账。Hold 的资金从付款钱包转入 `holds` 系统账户，Capture 再从 `holds` 转给收款钱包，Release 则退回原钱包。

```mermaid
sequenceDiagram
    autonumber
    participant O as transfer orchestrator
    participant H as wallet HoldService
    participant D as wallet domain/store
    participant DB as PostgreSQL

    O->>H: Hold(hold_id=transfer.id, owner_id, wallet_id, amount)
    H->>D: as_user(owner_id).hold(hold_id, wallet_id, amount)
    D->>D: 校验金额、币种与钱包归属
    D->>DB: 事务：锁 wallet 账户后先查 get_hold(hold_id)
    alt 已有 hold 且 wallet/amount 相同（重试）
        DB-->>D: 已有 hold
        D-->>H: 返回已有 hold（即使钱包现已冻结）
    else 已有 hold 但条款不同
        D-->>H: 409 hold_conflict
    else 无已有 hold
        D->>DB: 事务内重读账户；frozen → 422 WalletFrozen
        D->>DB: 余额不足 → 422 InsufficientFunds
        D->>DB: 写 transaction 与分录（wallet 借记 / holds 贷记）<br/>插入 holds(status=held)，提交
        D-->>H: Hold(held)
    end
    H-->>O: 200 HoldResponse / 4xx Result

    O->>H: Capture(hold_id, to_wallet_id)
    H->>D: capture(hold_id, to_wallet_id)
    D->>D: 校验目标钱包为 wallet 且存在
    D->>DB: 事务：FOR UPDATE 锁 hold
    alt 已 captured 且目标钱包相同（重试）
        D-->>H: 返回已有 hold（幂等）
    else hold 状态不是 held
        D-->>H: 422 HoldSettled
    else 仍为 held
        D->>D: 校验目标币种与 frozen
        D->>DB: 分录（holds 借记 / 目标钱包贷记）<br/>更新 hold=captured、settled_to、settle_tx_id
        D->>DB: 写 outbox: wallet.transfer.completed.v1
        D-->>H: Hold(captured)
    end

    O->>H: Release(hold_id)
    H->>D: release(hold_id)
    D->>DB: 事务：FOR UPDATE 锁 hold
    alt 已 released（重试）
        D-->>H: 返回已有 hold（幂等）
    else hold 状态不是 held
        D-->>H: 422 HoldSettled
    else 仍为 held
        D->>DB: 分录（holds 借记 / 原钱包贷记）<br/>更新 hold=released（不写 wallet 事件）
        D-->>H: Hold(released)
    end
```

幂等与冻结的先后顺序：`place_hold_in` 先查已有 `hold_id`，再为「新建 hold」重读账户并检查 `frozen`。因此 Hold 已提交但响应丢失、随后钱包被冻结时，saga 重试会拿回旧 hold 并继续推进，而不是收到 `wallet_frozen` 后被 `pending -> failed` 卡住资金。

## 3. 转账业务（Transfer Saga）

### 3.1 创建转账与正常 Saga 完成（风险允许）

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant T as transfer handler
    participant TS as transfer service
    participant DB as PostgreSQL
    participant HO as wallet HoldService
    participant WDB as wallet DB
    participant O as orchestrator
    participant RK as risk screener

    C->>G: POST /v1/transfers<br/>Idempotency-Key: k3 {from,to,amount,currency}
    G->>G: 校验 Idempotency-Key 1–255，读请求体
    G->>T: TransferService.CreateTransfer mTLS gRPC<br/>请求体字段 idempotency_key=k3
    T->>T: 校验 bearer token
    T->>TS: Service::create(user_id, k3, request)
    TS->>TS: 校验 key、字段（UUID、金额、3 位币种）
    alt 该用户已用 k3 创建过
        TS->>DB: 查询 transfers(user_id, idempotency_key)
        DB-->>TS: 已有 transfer
        alt from/to/amount/currency 全部一致
            TS-->>T: Transfer + was_replayed=true
            T-->>G: CreateTransferResponse + Idempotent-Replayed metadata
            G-->>C: 200 OK + Idempotent-Replayed: true
        else 任意字段不同
            TS-->>T: 422 idempotency_key_reused
            G-->>C: 422 idempotency_key_reused
        end
    else 新转账
        TS->>HO: DescribeWallet(from)、DescribeWallet(to) mTLS gRPC
        HO->>WDB: 查询 kind=wallet 的归属、币种、frozen
        WDB-->>HO: WalletDetails
        HO-->>TS: 钱包信息
        TS->>TS: 校验 from 属于调用者、币种一致、均未冻结
        TS->>DB: INSERT transfers(state=pending, trace_context)<br/>UNIQUE(user_id, idempotency_key) ON CONFLICT DO NOTHING
        DB-->>TS: Transfer
        Note over TS,DB: 并发同 key：ON CONFLICT 不插入，重查后比较四字段
        TS->>O: wake()
        TS-->>T: Transfer + was_replayed=false
        T-->>G: CreateTransferResponse
        G-->>C: 202 Accepted transfer JSON

        Note over O,DB: 异步：每个副本循环 claim 到期 transfer（租约 + version CAS）
        O->>DB: claim：UPDATE state IN (pending,in_review,funds_held,compensating)<br/>SET next_attempt_at=lease_until, version=version+1<br/>ORDER BY next_attempt_at LIMIT n FOR UPDATE SKIP LOCKED
        DB-->>O: Transfer(pending, version=v)
        O->>RK: screen(transfer)（仅 pending 评估风控）
        RK->>HO: DescribeWallet(to) mTLS gRPC
        HO->>WDB: 查询钱包 frozen / created_at
        WDB-->>HO: WalletDetails
        HO-->>RK: WalletDetails
        RK->>DB: paid_before(user_id, to)（state=completed）
        RK->>RK: FX 折美元、Redis velocity 滑动窗口<br/>（Redis 不可用 → recent_unknown → Review）
        RK-->>O: Assessment {decision: Allow, reasons}
        O->>DB: 写入 risk_decisions（当前为独立调用）
        O->>HO: Hold(hold_id=transfer.id, from, amount, currency) mTLS gRPC
        HO->>WDB: 锁钱包 → 查已有 hold → 校验 frozen/余额<br/>wallet 借记 / holds 贷记，hold=held，提交
        HO-->>O: 200 HoldResponse
        O->>DB: advance CAS(id, state=pending, version=v) → funds_held<br/>同事务写 transfer_steps（hold/succeeded），无 outbox
        O->>DB: 下一轮 claim funds_held 行（同副本或其他副本）
        O->>HO: Capture(hold_id=transfer.id, to) mTLS gRPC
        HO->>WDB: 结算 hold：holds 借记 / to 贷记；hold=captured<br/>outbox: wallet.transfer.completed.v1
        HO-->>O: 200 CaptureResponse
        O->>DB: advance CAS → completed，同事务写 step（capture/succeeded）<br/>outbox: transfer.completed.v1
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
    RK-->>O: Review（risk reasons）
    O->>DB: 写入 risk_decisions（decision=review）
    O->>HO: Hold(hold_id=id, from, amount) mTLS gRPC
    HO->>WDB: 幂等 hold 事务（wallet → holds）
    HO-->>O: Hold(held)
    O->>DB: advance CAS → in_review；step=hold/succeeded<br/>next_attempt_at = now + review_timeout（默认 24h）<br/>outbox: transfer.review_required.v1
    Note over DB,O: in_review 到期前不会被 claim；审核与超时通过 state/version 互斥

    alt reviewer 批准（超时前）
        RV->>TH: ApproveTransfer mTLS gRPC（admin/ops 证书 + reviewer JWT）
        TH->>TH: 校验 reviewer 角色与 note 非空
        TH->>TS: Service::review(id, Verdict{approve:true, note})
        TS->>TS: 读取 transfer；CAS 校验 state=in_review + version
        TS->>DB: 事务 advance → funds_held；插入 approve decision、step、audit_log
        DB-->>TS: commit
        TS-->>TH: Transfer(funds_held)
        TH-->>RV: ApproveTransferResponse
        TS->>O: wake()
        O->>DB: claim funds_held
        O->>HO: Capture(hold_id=id, to) mTLS gRPC
        HO->>WDB: 结算 hold（holds → to），hold=captured<br/>outbox: wallet.transfer.completed.v1
        HO-->>O: CaptureResponse
        O->>DB: advance CAS → completed，写 step；outbox: transfer.completed.v1
    else reviewer 拒绝（超时前）
        RV->>TH: RejectTransfer mTLS gRPC（admin/ops 证书 + reviewer JWT）
        TH->>TH: 校验 reviewer 角色与 note 非空
        TH->>TS: Service::review(id, Verdict{approve:false, note})
        TS->>DB: 事务 advance → compensating；failure_reason=review_rejected<br/>插入 reject decision、step、audit_log
        DB-->>TS: commit
        TS-->>TH: Transfer(compensating)
        TH-->>RV: RejectTransferResponse
        TS->>O: wake()
        O->>DB: claim compensating
        O->>HO: Release(hold_id=id) mTLS gRPC
        HO->>WDB: 释放 hold（holds → 原钱包），hold=released
        HO-->>O: ReleaseResponse
        O->>DB: advance CAS → reversed，写 step；outbox: transfer.failed.v1
    else 审核超时（默认 24h）
        O->>DB: claim in_review（next_attempt_at 到期后）
        Note over O: 转移表 InReview 行动作 TimedOut<br/>→ rejection("review_timed_out")
        O->>DB: advance CAS → compensating；failure_reason=review_timed_out<br/>写 step（review/rejected）
        O->>HO: Release(hold_id=id) mTLS gRPC
        HO->>WDB: 释放 hold（holds → 原钱包），hold=released
        HO-->>O: ReleaseResponse
        O->>DB: advance CAS → reversed，写 step；outbox: transfer.failed.v1
    end
    Note over O,WDB: Capture 被拒（如目标钱包冻结）同样进入 compensating → Release → reversed；<br/>release 目前没有终态拒绝分支，钱包拒绝会按退避重试
```

### 3.3 状态机转移表

`transfer` 的状态机只有一张 `TRANSITIONS` 表（`services/transfer/src/domain/state.rs`）；`can_become`、`is_final` 和 orchestrator 的步骤都从它派生：

| from | step | action | next（成功 / 审核通过） | review（风控送审） | rejected（拒绝 / 超时） |
| --- | --- | --- | --- | --- | --- |
| `pending` | `hold` | `Hold` | `funds_held` | `in_review` | `failed` |
| `in_review` | `review` | `TimedOut` | `funds_held`（approve） | — | `compensating` |
| `funds_held` | `capture` | `Capture` | `completed` | — | `compensating` |
| `compensating` | `release` | `Release` | `reversed` | — | — |

`completed` / `failed` / `reversed` 没有行，即终态。执行层面：claim 得到的 `version` 是 fencing token；`advance` 用 `(id, state, version)` CAS，并在同一事务写 `transfer_steps` 与 outbox；失败时 `retry` 递增 `attempts`、设置带 jitter 的指数退避 `next_attempt_at`（上限 60 秒）并记录 step；旧 worker 的写入因 version 不匹配变成 stale 被丢弃。`pending` 的 `review` 分支会先执行 `Hold` 再进入 `in_review`，审核期间的退款由 `compensating` 的 `Release` 完成。

## 4. 幂等与重试（跨服务）

### 4.1 钱包写操作：`Idempotency-Key` 与 `Idempotent-Replayed`

`Idempotency-Key` 是客户端请求头，Gateway 读出后放进 gRPC 请求体的 `idempotency_key` 字段（不是 gRPC metadata）；服务端的 `Idempotent-Replayed: true` 通过 gRPC response metadata 返回，再由 Gateway 翻成 HTTP 响应头。

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant S as wallet handler
    participant K as Idempotency Store
    participant Redis as Redis
    participant DB as PostgreSQL

    C->>G: 写请求 + Idempotency-Key: k
    G->>G: 读取 header，校验 1–255 字符
    G->>S: WalletService.Deposit/Transfer/Convert mTLS gRPC<br/>请求体字段 idempotency_key=k
    S->>S: 校验 bearer token；scope=caller<br/>fingerprint=SHA-256("gRPC " + method + 换行 + protobuf 请求体)
    S->>K: run(Key{scope, k, fingerprint})
    K->>Redis: GET idempotency:{scope}:k（可选快路径）
    alt Redis 命中且指纹相同
        Redis-->>K: 已保存响应
        K-->>S: Response(replayed=true)
    else Redis 未命中/不可用，查 PostgreSQL
        K->>DB: claim：INSERT idempotency_keys(in_progress)<br/>ON CONFLICT (scope, key) DO NOTHING
        alt claim 成功（新 key）
            K-->>S: proceed（首次执行）
        else 已存在该 key
            K->>DB: SELECT ... FOR UPDATE（fingerprint / status / locked_at）
            alt fingerprint 不同
                K-->>S: 42202 idempotency_key_reused
            else status=completed
                K-->>S: 保存的响应（replayed=true）
            else in_progress 且 locked_at 未过 60s
                K-->>S: 40901 request_in_progress
            else in_progress 且超过 60s（abandoned）
                K->>DB: UPDATE locked_at=now()
                K-->>S: proceed（接管重跑）
            end
        end
    end
    opt proceed（首次执行或接管）
        S->>DB: 业务事务：锁钱包、写 entries/outbox<br/>并 UPDATE idempotency_keys(completed, 响应)
        DB-->>K: commit
        K->>Redis: SET idempotency:{scope}:k（1h 缓存，失败不影响成功）
        K-->>S: Response(replayed=false)
    end
    S-->>G: gRPC 响应；仅重放时带 metadata Idempotent-Replayed: true
    G-->>C: HTTP 响应；仅重放时带 Idempotent-Replayed: true
    Note over K,DB: 业务失败会释放 in_progress key，允许重试；<br/>idempotency_keys 24h 过期，由清理任务删除
```

- 指纹覆盖 RPC method 与整个 protobuf 请求体，因此换方法、换钱包/金额/币种都会变成指纹不匹配。
- `scope` 是调用者用户 UUID，不同用户使用相同 key 互不影响。
- 重放响应与首次响应逐字节一致；`Idempotent-Replayed` 只表示「没有重新执行」。Gateway 在 CORS 中暴露该响应头。
- 若请求仍在执行（租约未过 60 秒），返回 `409 RequestInProgress`；失败请求会删除 `in_progress` 记录，随后可重试。

### 4.2 转账创建：唯一约束幂等

`transfer` 不使用上面的 `idempotency_keys` 表，而是在 `transfers` 上建 `UNIQUE(user_id, idempotency_key)`，记录永久保留：

```mermaid
sequenceDiagram
    autonumber
    participant C as 客户端
    participant G as gateway
    participant T as transfer 服务
    participant DB as PostgreSQL

    C->>G: POST /v1/transfers + Idempotency-Key: k
    G->>T: CreateTransfer(idempotency_key=k)
    T->>DB: SELECT transfers WHERE user_id=? AND idempotency_key=?
    alt 已存在
        DB-->>T: 已有 transfer
        alt from/to/amount/currency 全部一致
            T-->>G: Transfer + was_replayed=true
            G-->>C: 200 OK + Idempotent-Replayed: true
        else 任意字段不同
            T-->>G: 422 idempotency_key_reused
            G-->>C: 422 idempotency_key_reused
        end
    else 不存在
        Note over T: 校验字段，并通过 wallet 预检 from/to（见 3.1）
        T->>DB: INSERT ... ON CONFLICT (user_id, idempotency_key) DO NOTHING
        alt 并发同 key，插入被跳过
            T->>DB: 重查并按四字段比较
            Note over T,DB: 参数一致 → 重放；不同 → 42202
        else 插入成功
            T-->>G: Transfer + was_replayed=false
            G-->>C: 202 Accepted
        end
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
    S->>DB: COMMIT；outbox_notify 触发器 pg_notify('outbox')
    DB-->>RL: LISTEN outbox 唤醒；失败时指数退避轮询（50ms → 5s）
    RL->>DB: SELECT ... WHERE published_at IS NULL<br/>ORDER BY seq LIMIT 100 FOR UPDATE SKIP LOCKED
    loop 按 seq 顺序发布；遇发布错误即停，避免后发先至
        RL->>JS: publish subject，Nats-Msg-Id=event_id，携带 traceparent
        JS-->>RL: ack
    end
    RL->>DB: 更新已发布前缀的 published_at 并提交
    RL->>DB: 定期删除超过 retention（默认 24h）的已发布行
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
    WK->>M: POST endpoint.url（JSON payload）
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
    W1->>PG: REPEATABLE READ READ ONLY 快照执行 5 项检查：<br/>trial_balance、unbalanced_transaction、overdrawn_wallet、<br/>holds_account、outbox_lag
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
