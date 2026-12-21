# ADR 0001：RPC 响应体携带 Result 错误信封

- 状态：已接受
- 日期：2026-12-21

## 背景

rust-micro 的 `Micro-Error` 只有 `id`、`code`、`detail` 和 `status`，无法稳定携带业务错误码和逐字段校验信息。此前 gateway、admin 和 transfer 客户端通过匹配 `detail` 文案推断 `insufficient_funds`、`quote_expired` 等业务码，既脆弱又会丢失字段校验的具体原因。

另外，rust-micro 客户端会把任何 `Micro-Error` 视为节点失败并可能标记节点不健康。参数校验失败、余额不足等正常业务拒绝不应污染服务发现健康状态。

## 决策

在 `crates/payments-shared/proto/common/v1/result.proto` 定义：

```proto
message Result {
  int32 err_code = 1;
  string message = 2;
  map<string, string> fields = 3;
}
```

所有 RPC 响应消息使用字段号 `100` 携带 `common.v1.Result result`。`result` 未设置表示成功，设置表示预期错误。

错误通道按语义划分：

- 4xx 预期错误（参数校验、认证、权限、不存在、冲突、业务规则拒绝）写入响应体的 `Result`。
- 5xx、内部错误、传输错误和框架错误继续使用 `rust_micro::Error`。
- `err_code` 使用 `int32`，由共享 `ErrorCode` 枚举统一抽象内置公共业务错误；前三位是 HTTP 状态码，后两位是稳定子码（如 `42203 = insufficient_funds`、`42208 = quote_expired`）。
- 具体错误信息写入 `message`，字段级校验文案写入 `fields`。
- `ErrorCode::{code, status, message, from_code}` 是错误码、HTTP 状态码和默认消息的唯一来源；未知或空错误码、以及出现在 `Result` 中的 5xx 错误码都按内部错误处理。
- `platform::rpc` 提供 `HasResult`、`finish` 和 `check`，服务端和客户端不各自实现信封逻辑。

由于服务尚未上线，本次直接切换所有 36 个响应消息、服务端 handler、客户端和测试，不保留 `Micro-Error` 文案兼容层或 `v2` proto 包。

gateway 与 admin 保留各自的 HTTP 前门职责，但删除基于文案的错误分类。gateway 的 `require_auth` 对缺失 token 返回 `WWW-Authenticate: Bearer`，上游 401 使用 `Bearer error="invalid_token"`。

## 后果

- 业务拒绝不再触发 rust-micro 节点不健康标记。
- 调用方可以依赖稳定的数值 `err_code`、`message` 和逐字段 `fields`，不需要解析英文文案。
- 新增内置业务错误时必须增加 `ErrorCode` 枚举项及其编号、默认消息和状态推导测试；未知编号会按内部错误处理。
- 5xx 仍通过 `Micro-Error` 传输，前门按状态码统一映射为 `ErrorCode::UpstreamUnavailable`、`ErrorCode::UpstreamTimeout` 或 `ErrorCode::Internal`。
- 所有 RPC 响应都多出一个可选的字段 `100`，线协议体积在成功路径上只增加空字段开销。

## 考虑过的替代方案

### 在 `Micro-Error` 上扩展字段

`rust-micro` 是外部依赖，错误结构需要保持 Go micro 兼容；同时客户端会把任何 `Micro-Error` 当作节点失败，无法解决健康状态污染问题。

### 保留 `Micro-Error` 并继续匹配文案

文案会随展示语言和措辞变化，字段校验信息仍会丢失，并且每个前门都需要维护一套重复且容易漂移的分类逻辑。

### 使用字符串业务错误码

字符串错误码在跨语言边界需要重复维护常量，容易拼写漂移；数值枚举更紧凑，配合 `message` 保留可读信息。

### 在 `Result` 中同时保留 `status` 和 `code`

状态码可由错误码唯一推导，重复携带会产生不一致风险。最终只保留 `err_code`，由共享注册表推导 HTTP 状态码。
