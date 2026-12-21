# 微付钱包（Flutter 手机 App）

基于 `micro-payments-rs` 业务设计的 C 端钱包 App：注册登录、多币种钱包、充值、同币种转账与人工审核状态跟踪、实时汇率兑换、流水与账单导出。

公网能力全部通过 `gateway` 的 `/v1/*` HTTP JSON 接口接入；App 不直连数据库、不持有 mTLS 证书。后台管理、Webhook、通知邮件属于运营/商户侧，不在这款面向用户手机 App 的范围内。

## 业务能力映射

| App 能力 | 网关接口 | 关键约束 |
| --- | --- | --- |
| 注册 / 登录 / 刷新 / 登出 / 当前用户 | `POST /v1/auth/register`、`/login`、`/refresh`、`/logout`、`GET /v1/auth/me` | 登录返回 access + refresh token；refresh token 轮换；写操作令牌过期自动刷新并单飞重试 |
| 开通钱包 | `POST /v1/wallets`，请求体 `{currency}` | 币种 `USD`、`EUR`、`GBP`、`JPY`；同一用户同一币种最多一个钱包 |
| 余额 / 钱包信息 | `GET /v1/wallets/{id}/balance`、`GET /v1/wallets/{id}` | 余额是 `{amount, currency}`，`amount` 是最小货币单位整数 |
| 充值 | `POST /v1/wallets/{id}/deposits`，请求头 `Idempotency-Key` | 金额为正整数最小单位且不超过 `100000000`；相同幂等键重放不会重复入账 |
| 钱包流水 | `GET /v1/wallets/{id}/entries?cursor=&limit=` | 按时间倒序分页；`direction` 为 `credit` / `debit`；默认 20 条，最大 100 条 |
| 账单导出 | `GET /v1/wallets/{id}/statement.csv?from=&to=` | 日期 `YYYY-MM-DD`，区间最长 12 个月；服务端返回 `text/csv` 附件 |
| 转账 | `POST /v1/transfers`、`GET /v1/transfers/{id}`，写操作带 `Idempotency-Key` | 仅同币种钱包互转；返回 202 与转账状态机；大额、新收款钱包或风控命中会进入 `in_review` 人工审核 |
| 转账状态 | 状态枚举 `pending`、`in_review`、`funds_held`、`completed`、`compensating`、`failed`、`reversed` | 非终态每 4 秒轮询详情，终态停止轮询；失败显示 `failure_reason` |
| 汇率报价 / 兑换 | `POST /v1/fx/quotes`、`POST /v1/fx/conversions`，兑换带 `Idempotency-Key` | 报价二选一填 `sell_amount` 或 `buy_amount`，另一个传 0；报价有 `expires_at`，过期需重新询价；兑换一次性消耗报价 |
| 兑换历史 | `GET /v1/fx/conversions?cursor=&limit=` | 需登录；只返回当前用户的已成交兑换，按成交时间倒序分页；默认 20 条，最大 100 条；`status` 当前恒为 `completed` |

网关错误信封统一为：

```json
{"error": {"code": 42203, "message": "insufficient funds", "request_id": "...", "fields": {"amount": "..."}}}
```

`ApiException` 在边界解析该信封并把常见业务码映射成中文可操作提示（余额不足、冻结、币种不一致、报价过期、幂等键复用、限流等）。

## 页面与交互

```mermaid
flowchart TD
    Splash[启动检查本地令牌] -->|无令牌 / 401| Login[登录]
    Splash -->|GET /v1/auth/me 成功| Home[底部四栏 Home]
    Login <--> Register[注册]
    Login -->|登录成功| Home
    Home --> Wallets[钱包]
    Home --> Transfers[转账]
    Home --> Fx[兑换]
    Home --> Profile[我的]
    Wallets --> WalletDetail[钱包详情]
    WalletDetail --> Deposit[充值弹层]
    WalletDetail --> Statement[账单导出弹层]
    Wallets --> CreateWallet[开通钱包弹层]
    Wallets --> AdoptWallet[关联已有钱包弹层]
    Transfers --> TransferCreate[发起转账]
    Transfers --> TransferDetail[转账详情 / 轮询]
    Fx --> Quote[报价卡片 + 倒计时]
    Quote --> Converted[兑换成功]
    Profile --> Logout[退出登录确认]
```

### 钱包 Tab

- 钱包卡片按币种着色，展示余额、币种与短 ID；下拉刷新逐个查询余额。
- 空状态引导开通钱包；右上角可粘贴钱包 ID 关联在其他设备创建的钱包。
- 钱包详情：余额卡、充值、导出账单、复制钱包 ID、分页流水（入账绿色 `+`，出账红色 `-`）。
- 充值弹层：金额输入按币种精度校验；同一金额重试复用幂等键，改动金额后重新生成，避免响应丢失后的重复入账。
- 账单弹层：近 7 天 / 30 天 / 90 天 / 1 年，拉取 CSV 并展示行数与预览，可一键复制完整 CSV。

### 转账 Tab

- 顶部入口与空状态均可发起转账。
- 账号列表展示演示收款账号（Bob / Carol 的 USD、EUR 钱包），点击可直接进入发起转账并预填收款钱包与匹配的付款钱包。
- 选择本机登记的付款钱包，填写收款钱包 UUID 与金额；付款钱包与演示账号默认收起为当前值，点击展开、选择后自动收起；确认转账固定底部安全区，避免被键盘或长列表遮挡。校验收款钱包 UUID 格式、同币种、付款与收款不同、金额合法；无付款钱包时可直接跳转钱包页开通。
- 提交后进入转账详情：状态徽章、状态说明、失败原因、金额、付款/收款钱包、时间；非终态每 4 秒自动刷新，也支持下拉刷新。
- 列表只跟踪本机发起的转账（最新 50 条），有活动状态时每 6 秒刷新；完整资金变动以钱包流水为准。

### 兑换 Tab

- 展示本机已开通钱包的币种；支持 `USD`、`EUR`、`GBP`、`JPY` 间兑换。
- 卖出金额 / 买入金额切换、币种选择与一键互换。
- 报价卡展示卖出、买入、手续费、精确十进制汇率与剩余有效期；过期禁用确认按钮并允许重新询价。
- 确认兑换复用该报价的幂等键；成功后展示交易号，页面提示兑换成功。
- 兑换历史从 `GET /v1/fx/conversions` 加载当前用户的兑换记录（时间、卖出/买入金额、汇率、手续费、状态、交易号），支持分页加载更多，展示加载、空态与失败重试；请求失败或离线时回退显示本机缓存（含本机成功提交的兑换与首次同步前的演示记录）。
- 仅当本机拥有至少两个不同币种钱包时开放币种选择与询价；否则提示并可直接跳转钱包页开通，避免询价后因缺少钱包导致兑换失败。

### 我的 Tab

- 语言支持跟随系统、简体中文和 English；切换后立即生效并持久化到本机。
- 用户邮箱、用户 ID、注册日期，支持复制 ID。
- 展示当前网关地址、令牌与本地数据说明。
- 退出登录需确认；本地退出始终完成，服务端不可达时仍清理令牌。

## 设计选择与数据形状

### 视觉设计（Focus Walk — Cozy Diorama Style）

界面采用 Auto Memory 中的 Focus Walk — Cozy Diorama Style 设计规范：暖纸底色、圆润几何无衬线（内置 Nunito，中文回退 PingFang SC）、28pt 圆角白色卡片、羽化阴影、朱红与天蓝点缀，以及黑色胶囊主按钮。货币以“橡皮印章”呈现，钱包卡片是带虚线撕口的明信片，转账用虚线路线连接付款与收款钱包，兑换报价是带倒计时印章的票据，账单是收据小票，个人页是旅行护照。

所有手账隐喻都承载真实信息（币种、余额、路线、状态、报价有效期），不遮挡金额精度、幂等键、审核状态或失败原因。产品事实见 [`PRODUCT.md`](PRODUCT.md)。

### 分层

```text
lib/
  main.dart / bootstrap.dart     # 依赖组装，可注入 http.Client 以便测试
  app.dart                       # MaterialApp + 根路由（还原中/未登录/已登录）
  app_services.dart              # AppServices + InheritedWidget AppScope
  theme.dart                     # Focus Walk 手账主题、色板与组件 tokens
  core/
    config.dart                  # API_BASE_URL，Android 模拟器默认 10.0.2.2:8080
    money.dart                   # 整数最小单位 Money、精确解析与格式化
    localization/                # AppStrings 中英文文案 + LocaleController
    json_helpers.dart            # 严格边界读取工具
    idempotency.dart             # 128 位随机十六进制幂等键
    api/                         # ApiClient、TokenStore、ApiException
    storage/                     # KeyValueStore：安全存储 / 内存实现
    widgets/                     # 通用卡片、按钮、金额输入、状态徽章等
  features/
    session/                     # User、AuthRepository、SessionController、登录/注册
    wallet/                      # 模型、WalletRepository、WalletRegistry、列表/详情/弹层
    transfer/                    # 模型与状态枚举、TransferRepository、TransferTracker、列表/创建/详情
    fx/                          # FxQuote、FxConversion、FxRepository、FxHistoryTracker、兑换页
    profile/                     # 我的
```

### 关键决策

1. **金额只用整数。** 网络传输与服务端一致使用最小货币单位；展示/输入解析从共享 `contracts/currencies.json` 读取币种精度做字符串与整数运算，不经过浮点；Dart 常量由 `tool/generate_currency_contract.dart` 生成。客户端开通钱包与兑换只展示 `USD`、`EUR`、`GBP`、`JPY`；共享精度契约仍包含 `KWD=3`，以兼容已有 KWD 钱包。
2. **令牌与自动刷新单飞。** `TokenStore` 将令牌存入 `flutter_secure_storage`；`ApiClient` 在访问令牌即将过期时主动刷新，收到 401 时合并并发请求为一次 `/v1/auth/refresh`，刷新失败清空会话并通知根路由回到登录页。刷新请求自身不带旧访问令牌，避免递归。
3. **幂等键绑定请求指纹。** 资金写操作（充值、转账、兑换）在本地为一次逻辑请求生成幂等键；相同载荷的重试复用同一键，修改金额/收款方等载荷变化后换新键；成功或切换报价后不再复用。
4. **钱包登记表。** 网关目前没有“列出我的钱包”接口，`WalletRegistry` 在本机按用户 ID 记录开通/关联的钱包（含币种、ID、创建时间），并支持通过钱包 ID 关联已有钱包。
5. **转账跟踪器。** 网关目前没有“列出我的转账”接口，`TransferTracker` 在本机记录最近 50 个转账 ID，通过 `GET /v1/transfers/{id}` 拉取最新状态；终态后停止轮询。
6. **边界解析。** JSON 在模型 `fromJson` 中逐字段校验类型；未知字段忽略，损坏的本地缓存跳过而非崩溃；错误响应由 `ApiException` 统一解析。
7. **轻量依赖。** 仅使用 Flutter SDK 自带的 `flutter_localizations`、`http`（网络）与 `flutter_secure_storage`（凭据存储）；状态管理用 Flutter 自带 `ChangeNotifier` / `InheritedWidget`，避免为单应用引入额外框架。
8. **兑换历史。** 页面先请求 `GET /v1/fx/conversions` 展示服务端记录，并把最新一页写入 `FxHistoryTracker` 的本机缓存；兑换成功后会先在本地追加该笔记录再重新拉取服务端历史。请求失败时回退显示本机缓存（最新 50 条），从未同步成功过的设备以演示记录兜底；`FxConversionPage` 解析 `conversions` 与 `next_cursor`，损坏的缓存条目会被跳过。
9. **中英双语。** `LocaleController` 支持跟随系统、简体中文和 English，并把偏好持久化到本机键值存储；界面文案通过 `AppStrings` 按当前语言解析，Material / Cupertino 系统组件同步本地化，运行中切换系统语言会立即刷新。校验、错误映射和状态模型通过 `AppStrings.current` 复用同一当前语言。

## 后端能力缺口与建议扩展

| 缺口 | 当前 App 处理 | 建议的最小后端扩展 |
| --- | --- | --- |
| 无法按当前用户列出钱包 | 本机 `WalletRegistry` + 粘贴钱包 ID 关联 | `GET /v1/wallets` 返回调用者的钱包列表；App 启动时同步替换本地登记表 |
| 无法列出用户转账 | 本机 `TransferTracker` 跟踪已发起转账；完整流水看钱包 entries | `GET /v1/transfers?cursor=&limit=` 按当前用户分页返回 |
| 无推送 / 站内信通道 | 详情页与列表轮询；通知仍走邮件 | 提供通知列表或 WebSocket/推送通道，实时推送 `in_review` / `completed` |
| 账单只能复制 CSV | 展示 CSV 预览与复制 | 接入文件保存/分享插件，或提供 JSON 对账单接口 |
| 无找回/修改密码、无冻结自助解冻 | 不提供入口 | 后续补充对应认证与钱包能力后再开放 |
| 报价币种仅四种 | 只开放 `USD/EUR/GBP/JPY` | 汇率源覆盖 `KWD` 后同步放宽 `fxCurrencies` |

## 运行与构建

要求 Flutter 3.24+（Dart 3.5+）。仓库包含 `lib/`、`test/`、说明以及 `android/`、`ios/` 平台工程；如需 Web 或桌面演示，可先运行 `flutter create --platforms=web,macos .` 生成对应目录。

```bash
cd mobile
flutter pub get
flutter run --dart-define=API_BASE_URL=http://localhost:8080
```

- iOS 模拟器访问宿主机网关：默认 `http://localhost:8080`。
- Android 模拟器：未指定 `API_BASE_URL` 时默认使用 `http://10.0.2.2:8080`。
- 真机：传入局域网或测试环境地址，例如 `--dart-define=API_BASE_URL=https://payments.example.com`。

## 自动验证

```bash
cd mobile
flutter analyze
flutter test
flutter build bundle
```

最近一次验收（Flutter 3.24.5 / Dart 3.5.4）：`flutter analyze` 0 issue，`flutter test` 55 项全部通过，`flutter build bundle` 成功产出 `build/flutter_assets/kernel_blob.bin`。

测试覆盖：

- `test/money_test.dart`：金额格式化（2/0/3 位小数、千分位、正负号）、精确解析、边界与非法输入。
- `test/models_test.dart`：钱包、流水、转账状态机、报价有效期、兑换记录 / 分页与令牌模型解析。
- `test/api_client_test.dart`：鉴权头与幂等键、查询参数过滤、并发 401 单飞刷新、主动刷新、刷新失败清会话、错误信封与中英文映射、超时。
- `test/fx_history_test.dart`：兑换历史加载 / 空 / 错误重试状态、记录展示、服务端历史缓存、本地持久化与演示数据兜底。
- `test/qa_audit_test.dart`：全入口/页面交互审计：登录注册校验与跳转、钱包开通/关联/充值/流水/账单、转账折叠选择器/单屏确认按钮/详情轮询/失败重试、兑换询价/过期/错误/历史、我的与退出；320×568 + 1.5× 字号无溢出与关键按钮触控尺寸检查。
- `test/localization_test.dart`：语言偏好解析与持久化、立即切换、跟随系统语言动态变化、英文 320×568 + 1.5× 字号全流程无溢出、开通钱包不展示 KWD。
- `test/app_flow_test.dart`：基于内存网关的端到端 Widget 流程：登录 → 开通钱包 → 充值 → 转账并轮询到完成 → 询价并兑换 → 从服务端加载兑换历史，以及接口失败时回退缓存历史；注册校验与登出；本地令牌恢复会话。
