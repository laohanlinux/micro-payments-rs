# ADR 0002：币种最小单位精度由共享契约提供

- 状态：已接受
- 日期：2026-12-21

## 背景

最小货币单位精度此前在 Rust `Currency`、notification 邮件格式化、Admin
前端和 Flutter `Money` 中各自维护。Admin 固定按 2 位小数显示，notification
只特判 JPY，导致 JPY、KWD 金额在部分客户端展示错误；新增币种也需要同步修改
多处。

## 决策

`contracts/currencies.json` 是币种到最小单位指数的唯一来源：
`EUR/GBP/USD = 2`、`JPY = 0`、`KWD = 3`。它属于跨语言契约，不归属于某一个
服务或客户端。

- Rust：`payments-shared` 在编译期内嵌契约，`Currency::minor_exponent` 只做
  契约查询；`money::{format, format_minor_units}` 是服务端唯一格式化器。
  notification、gateway statement CSV、wallet statement CSV 与 trial-balance
  CSV 共用它。
- Admin：`web/admin/src/format.ts` 直接导入同一 JSON，使用整数与字符串运算
  格式化最小单位，不再使用 `/ 100` 或浮点 `toFixed`。
- Mobile：`mobile/tool/generate_currency_contract.dart` 从同一 JSON 生成
  `currency_contract.g.dart`；`money.dart` 的展示与输入解析共用该映射。
- 未收录币种不猜测精度：Rust 返回 `MoneyFormatError::UnsupportedCurrency`
  （notification 将其作为永久事件错误），Admin 显示原始最小单位与币种代码，
  Mobile 抛出本地化的“不支持币种”异常。

## 后果

- JPY 与 KWD 在各客户端显示一致：`1500 JPY`、`1.500 KWD`。
- 新增币种只需修改 `contracts/currencies.json`，并重新生成移动端 Dart
  常量；Rust 和 Admin 直接读取契约。
- 跨语言测试使用同一 JSON 夹具覆盖 USD、JPY、KWD、负数和未知币种，防止再次
  漂移。
- 移动端生成文件需要随契约提交；`flutter test` 会校验它与 JSON 完全一致。

## 考虑过的替代方案

### 各客户端各自维护精度表

这是此前方案，已经产生 Admin 与 notification 的错误渲染；新增币种需要多处
同步。

### 通过运行时 HTTP 接口下发币种元数据

移动端离线缓存、Admin 首屏和单元测试都需要额外加载态或回退，并且表单格式化
会被网络可用性影响。当前契约小且稳定，编译期内嵌更适合。

### 在共享服务中提供格式化 RPC

金额展示属于客户端适配器职责；每个网络格式化请求会增加延迟和失败面。共享
契约让每个客户端保留一个本地格式化器，同时保证规则一致。
