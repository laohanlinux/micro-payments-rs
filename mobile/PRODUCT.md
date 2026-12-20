# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

## Stack

Flutter 3.24 / Dart 3.5 mobile app (`mobile/`), targeting iOS and Android.

## Users

Consumers managing multi-currency wallets on their phone: checking balances,
depositing, sending same-currency transfers, tracking manual review, and
exchanging between currencies.

## Product Purpose

微付钱包 (Micro Pay) is the consumer wallet app for `micro-payments-rs`. It
turns the gateway's auth, wallet, transfer, and FX capabilities into a calm,
trustworthy mobile experience. Success means a user can see balances, move
money, and understand every status without ambiguity.

## Positioning

The app is a quiet travel journal for money: every currency is a keepsake
stamp, every transfer is a route, and every FX quote is a short-lived ticket.
It keeps the full payment truth (integer minor units, idempotency keys, review
states, quote expiry) while feeling warm and personal rather than like a bank
dashboard.

## Operating Context

All public capabilities go through the gateway's `/v1/*` HTTP JSON API; the app
never connects to databases or holds mTLS certificates. Amounts are integer
minor units; wallet registry, transfer tracking, and FX history cache live on
the device. The UI ships Simplified Chinese and English and follows the system
locale unless the user chooses a language.

## Capabilities and Constraints

- Auth: register, login, refresh rotation, logout, current user.
- Wallets: open, link by ID, balances, deposits with idempotency, entries
  pagination, CSV statement export.
- Transfers: same-currency transfers, status polling, manual review, failure
  reasons, local tracking of recent transfers.
- FX: quotes with expiry, conversion with idempotency, server history with
  local cache fallback, USD/EUR/GBP/JPY.
- Constraints: no server wallet-list or transfer-list endpoint yet; KWD is
  excluded from the open-wallet picker but remains format-compatible.
- Accessibility: 44pt touch targets, Dynamic Type support, zh/en, small-screen
  layouts down to 320x568 at 1.5x text scale.

## Brand Commitments

- Name: 微付钱包 / Micro Pay.
- Visual direction is pinned by the Focus Walk — Cozy Diorama Style design
  note: warm paper surfaces, rounded geometric type, 24–28pt cards, feather
  shadows, vermilion + sky accents, black pill primary actions, and travel
  journal keepsakes (stamps, postcards, routes, tickets) doing real UI work.

## Evidence on Hand

- Business capability map, API constraints, and flows: `mobile/README.md`.
- Design reference: Auto Memory note
  `1m/design/style-skills/design-skill-focus-walk-cozy-diorama-style`.
- QA coverage: `mobile/test/qa_audit_test.dart`, `localization_test.dart`,
  `app_flow_test.dart`.

## Product Principles

1. Show the real money state first; warmth never hides an error or a status.
2. Every keepsake metaphor must carry information (currency, route, status,
   quote expiry), never decoration alone.
3. Calm, non-shaming copy in both languages; explain the next step.
4. Preserve the exact payment mechanics: integer money, idempotency, polling,
   and offline cache fallbacks.
