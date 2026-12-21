# Shared contracts

`currencies.json` is the single source of truth for currency minor-unit
precision. Each key is an ISO 4217 three-letter currency code and each value is
the number of decimal places in that currency's minor unit.

## Consumers

- Rust (`crates/payments-shared/src/money/currency.rs`) embeds the JSON at
  compile time. `payments_shared::money::{format, format_minor_units}` is the
  formatter used by notification emails, gateway statements, wallet statements,
  and trial-balance reports.
- Admin web (`web/admin/src/format.ts`) imports the JSON directly.
- Mobile (`mobile/lib/core/currency_contract.g.dart`) is generated from the
  JSON by `cd mobile && dart run tool/generate_currency_contract.dart`.

## Adding a currency

1. Add `"CODE": exponent` to `currencies.json`.
2. Run the mobile generator command above.
3. Run the Rust, web, and mobile test suites. The cross-client tests fail if the
   generated Dart constants drift from the JSON.

`KWD` remains in the contract so existing wallets and reports format with three
decimals, even though the mobile wallet-opening picker only offers `USD`,
`EUR`, `GBP`, and `JPY`.
