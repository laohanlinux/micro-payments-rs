# 术语表

## RPC Result

`common.v1.Result` 是跨服务 RPC 响应体中的统一错误信封，字段为 `int32 err_code`、`message` 和 `fields`。每个响应消息都用字段号 `100` 携带可选的 `result`；未设置表示成功，设置表示调用方或业务域可以处理的 4xx 错误。

## 预期错误

预期错误是调用方可以理解并采取行动的 4xx 错误，例如参数校验失败、未认证、无权限、资源不存在、冲突和业务规则拒绝。预期错误通过 `Result` 返回，不写入 rust-micro 的 `Micro-Error` 元数据。

## 内部与传输错误

内部错误、依赖故障、超时和框架错误保留在 `rust_micro::Error` / `Micro-Error` 中。它们表示服务本身或链路不可用，而不是一次可解释的业务拒绝。

## `err_code`

稳定的 `int32` 公共业务错误码，由 `payments_shared::platform::errors::ErrorCode` 统一枚举和映射。前三位是 HTTP 状态码，后两位是同类错误内的稳定子码：例如 `40100` 表示未认证，`42200` 表示参数校验失败，`42203` 表示余额不足，`42208` 表示报价过期。`err_code / 100` 即 HTTP 状态码。

## `message`

`message` 保存面向调用方的可读错误信息或具体原因；`err_code` 只表达稳定的错误分类，不承载展示文案。

## 字段错误

`Result.fields` 保存字段名到具体校验文案的映射，例如 `{"amount": "must be positive"}`。它避免跨 RPC 后只剩 `invalid input: amount` 而丢失具体原因。

## `ErrorCode` 注册表

`ErrorCode` 是内置公共业务错误的唯一来源，负责 `code()`、`status()`、默认 `message()` 和 `from_code()`。未知或空的 `err_code` 视为内部错误；5xx 错误码不应出现在 `Result` 中。

## 前门翻译

gateway 和 admin 是 HTTP 前门。它们把 `Result` 或 `Micro-Error` 转成公开 HTTP 错误体，但不通过匹配错误文案来猜测业务码。gateway 自己负责缺失 bearer token 的 `WWW-Authenticate: Bearer`，上游 401 使用 `Bearer error="invalid_token"`。

## RPC 错误边界

`payments_shared::platform::rpc` 提供共享边界，内部 `AppError` 持有 `ErrorCode`、`message`、可选字段错误和错误源：

- `HasResult`：响应类型携带错误信封的能力。
- `finish`：服务端把 `Result<T, AppError>` 转成响应或 `Micro-Error`。
- `check`：客户端把响应信封或 `Micro-Error` 统一转成 `AppError`。

前门仍保留自己的调用上下文、超时、鉴权挑战、重放头和 HTTP 响应细节。
