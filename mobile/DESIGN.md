# Design — Focus Walk (Micro Pay)

<!-- impeccable:design-schema 1 -->

## Direction

**Focus Walk — Cozy Diorama Style**, adapted to a multi-currency wallet: money
is kept like a quiet travel journal. Every currency is a rubber stamp, every
transfer is a dotted route, every FX quote is a short-lived ticket, and every
statement is a receipt slip. The warmth never hides the payment truth: balances,
review states, failure reasons, quote expiry, and idempotency stay explicit.

## World

### Palette (`lib/theme.dart` → `FocusColors`)

| Role | Token | Value |
| --- | --- | --- |
| Screen paper | `paper` | `#F8F7F3` |
| Card surface | `canvas` | `#FFFFFF` |
| Field surface | `surface` | `#F6F7F9` |
| Primary ink | `ink` | `#111418` |
| Secondary ink | `inkSoft` | `#5C636E` |
| Accessible muted ink | `inkMuted` | `#636B76` |
| Decorative ink | `inkFaint` | `#8A919C` |
| Hairline | `line` | `#E6E8EC` |
| Warm accent | `accent` / `accentDeep` | `#D9573F` / `#B4452F` |
| Calm sky | `sky` / `skyDeep` | `#4B8BD0` / `#2F6CAE` |
| Success | `green` / `greenDeep` | `#4EBE88` / `#1F6E4C` |
| Warning | `amber` / `amberDeep` | `#E29A42` / `#9A5A12` |
| Error | `error` | `#B3453A` |

Currency stamps use pastel pairs (`CurrencyVisual`): USD sky, EUR lilac, GBP
sage, JPY amber, KWD terracotta. Accent coverage stays small (stamps, active nav
pill, focus rings, primary emphasis); primary CTAs are ink black pills.

### Type

- Bundled rounded geometric sans: **Nunito** (`400/600/700/800`) in
  `assets/fonts/`.
- Fallback stack: `SF Pro Rounded`, `PingFang SC`, `Noto Sans SC`,
  `Noto Sans CJK SC`, `sans-serif` for CJK and missing weights.
- Display/headings `w800`, tight tracking (`-0.2` to `-0.9`); body `w500`,
  line-height 1.5–1.55; money uses tabular figures.
- CJK renders in the platform rounded/clean sans (PingFang SC on iOS) with the
  same weight hierarchy.

### Shape and depth

- Cards and sheets: `28` radius; small cards and fields: `20–24`; controls and
  chips: full pill (`999`).
- Cards: white surface, `#E6E8EC` hairline, feather-soft shadow
  (`0 12 28 rgba(17,20,24,.05)` plus a tight `0 2 6` lift). Smaller list cards
  use `FocusShadows.subtle`.
- Sheets and dialogs use the warm paper surface with `28` radius.

### Keepsake metaphors doing real UI work

- **Currency stamp** (`CurrencyStamp`): circular double-ring stamp carrying the
  currency code; identifies each wallet and FX pair.
- **Postcard** (`AppCard` + dashed `DashedDivider`): wallet balance cards and
  quote cards; the dashed rule separates identity from the action/details row.
- **Route** (`RouteLine`): dotted curved line with start pin and end pin between
  payer and recipient wallet IDs on transfer tiles and detail.
- **Ticket** (FX quote card): perforated header, countdown stamp, sell/buy/fee/
  rate rows, and a black confirm pill.
- **Receipt** (statement preview): warm paper slip with dashed perforation and
  monospace CSV data.
- **Passport** (profile): monogram stamp avatar, identity facts, and the
  session/language sections.
- **Onboarding still life** (`KeepsakeHero`): geometric postcard, ticket, USD/EUR
  stamps, airplane stamp, and coin on warm paper — crisp vector composition
  instead of a fake 3D scene (image generation was unavailable in this build).

### Motion

- One authored grammar: `Cubic(0.22, 1, 0.36, 1)` at 240–380ms.
- Page transitions: 55%→100% fade plus a 3.5% upward settle.
- Primary buttons: gentle 0.97 stamp-press scale and light haptic on press.
- Hero: one-shot fade/rise on first paint.
- Active nav pill animates over 240ms.
- All motion honors `MediaQuery.disableAnimations` (returns the static state).

## Components

- `AppCard` — paper postcard surface with optional tap and shadow override.
- `PrimaryButton` / `SecondaryButton` — black pill CTA / white pill secondary.
- `SoftIconButton` — 46pt white circle with hairline + 44pt icon target.
- `EmptyState` — stamp-ring illustration, warm copy, black pill action.
- `ErrorBanner` / `InfoNote` — warm error paper / quiet marginalia.
- `StampTag` / `TransferStateChip` — status as a dot-and-text stamp.
- `CurrencyPill` — pastel dot + currency code for available wallets.
- `IconBubble` — pastel circular icon holder (quick actions, entries, accounts).
- `AmountField` — 20pt bold amount, currency suffix, rounded 20 field.
- `HomeShell` — floating white capsule nav with a terracotta active pill.

## Screen Patterns

- **Auth**: keepsake hero, brand mark, three feature pills, white form card,
  black CTA; compact hero and feature-pill hiding on short viewports.
- **Wallets**: greeting masthead, white postcard cards with currency stamp,
  large tabular balance, dashed rule, wallet ID + right-aligned details link.
- **Wallet detail**: balance passport card with pastel wash corner; three
  quick-action cards with pastel bubbles; journal entry list with credit/debit
  stamp bubbles.
- **Transfers**: new-transfer postcard, recipient account postcards with
  initials stamps, tracked transfers with route line and status stamp; create
  form uses compact option selectors and a pinned bottom confirm bar that
  respects keyboard insets.
- **FX**: compact single-screen form (available wallet pills, currency
  dropdowns, swap, pill segmented control, amount, black CTA), ticket-style
  quote card with countdown stamp, postcard history list.
- **Profile**: passport card, compact info rows, pill language chips, warm
  destructive sign-out row + dialog.

## Accessibility

- 44pt minimum touch targets for all icon buttons and primary controls.
- Contrast: ink/inkSoft/inkMuted on paper and white meet AA; accent fills use
  `accentDeep` for text/icons; colored status pills use deep foregrounds.
- Dynamic Type: layouts wrap and scroll at 320×568 with 1.5× text scale; no
  fixed-height text containers.
- Semantics: nav items expose button/selected/label; option selectors expose a
  single button label; decorative currency stamps are excluded from semantics
  where adjacent text already names the currency.
- zh/en copy preserved; error messages name the problem and recovery.
