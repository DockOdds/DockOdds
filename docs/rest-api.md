# DockOdds External & Record-Keeping REST API (`/api/v1/*`)

DockOdds includes an optional, security-hardened Bearer-authenticated REST API for personal scripts, iOS Shortcuts, webhooks, Home Assistant, and AI assistants to manage your **to-dos, calculations, balances, and bet ledger**.

> **Record-keeping & maths only — no bet placement:** `/api/v1/*` has no bookmaker or exchange credentials and cannot place bets. You always check live odds and place every bet yourself; these endpoints only update your private DockOdds tracker and run calculators.
>
> **New to setting up the DockOdds API?** See the step-by-step **[Setup & Integration Guide](https://dockodds.co.uk/agents.md)** covering 1-click Railway spin-up, email-only PropLine API setup (1,000 req/day free), and full workflow recipes.

## Security Model

- **Disabled by default:** All `/api/v1/*` routes return `403 Forbidden` until explicitly enabled in **Settings → APIs & Quota → Agent & External REST API** (or via `PUT /api/settings/external-api`).
- **One-time Bearer tokens (`dockodds_fb_...`):** Tokens are generated with 256 bits of CSPRNG entropy. Only the **SHA-256 hex hash** is persisted inside `/data/private/secrets.sqlite` (`0600`) and verified in constant time (`subtle::ConstantTimeEq`).
- **Rate limiting & bounded bodies:** Failed token attempts are rate-limited (`10` failures per 60 seconds → `429 Too Many Requests`). Request bodies are capped at `128 KiB`.
- **Safe retries with `Idempotency-Key`:** `POST /api/v1/free-bets`, `POST /api/v1/todos`, and `POST /api/v1/bets` accept an `Idempotency-Key` header (1–128 printable ASCII chars, no spaces) so retries never create duplicates.
- **Active bookmaker checks:** Creating to-dos, offers, free bets, or logging bets validates that the bookmaker exists and is not `Gubbed`.

---

## Enabling & Generating a Token

1. Sign in to DockOdds and open **Settings → APIs & Quota**.
2. Under **Agent & External REST API**, toggle **Enable External API** on.
3. Click **Generate token** and copy the `dockodds_fb_...` secret immediately (it is shown only once; you can rotate or revoke it anytime).

**Headers for every `/api/v1/*` request:**

```http
Authorization: Bearer dockodds_fb_YOUR_TOKEN
Content-Type: application/json
```

---

## Endpoint Directory

| Group | Method | Endpoint | Purpose |
| --- | --- | --- | --- |
| **Bookmakers** | `GET` | `/api/v1/bookmakers` | List active (non-gubbed) bookmakers, balances & welcome offers |
| **Balances** | `GET` | `/api/v1/balances` | List all recorded bookmaker balances and totals |
| | `GET` | `/api/v1/bookmakers/{id}/balance` | Read one bookmaker's recorded cash & free-bet balance |
| | `PUT` | `/api/v1/bookmakers/{id}/balance` | Set a bookmaker's cash & free-bet balance |
| | `PUT` | `/api/v1/exchanges/{id}/balance` | Set an exchange's balance (`smarkets`, `betfair_ex_uk`, `matchbook`) |
| **Deposits** | `GET` | `/api/v1/deposits` | Bankroll rollup across exchanges, bookmakers & recent deposits/withdrawals |
| | `POST` | `/api/v1/deposits` | Record a deposit or withdrawal (optionally updating venue balance) |
| | `DELETE` | `/api/v1/deposits/{id}` | Delete a deposit/withdrawal entry |
| **To-Dos** | `GET` | `/api/v1/todos` | List pending to-dos (`?book=<id\|name>&mode=qualifying\|freebet`) |
| | `POST` | `/api/v1/todos` | Create 1–20 qualifying or free-bet to-dos (single or acca) atomically |
| | `GET` | `/api/v1/todos/{id}` | Fetch a single pending to-do by ID |
| | `PUT` | `/api/v1/todos/{id}/stake` | Update or clear the planned stake on a pending to-do |
| | `PUT` | `/api/v1/todos/{id}/offer` | Link or unlink a pending to-do to an `offer_group` |
| | `DELETE` | `/api/v1/todos/{id}` | Delete a pending to-do |
| **Free Bets** | `GET` | `/api/v1/free-bets` | List pending free-bet to-do reminders ordered by due date |
| | `POST` | `/api/v1/free-bets` | Add 1–20 pending free-bet to-do reminders atomically |
| **Offers & EV** | `GET` | `/api/v1/offers` | Profit-per-offer rollups across linked qualifying & free bets |
| | `POST` | `/api/v1/offers` | Create linked qualifying + free-bet offer to-dos (with True EV guard) |
| | `GET` | `/api/v1/ev` | Inspect empirical personal EV rates & pending offer EVs |
| | `POST` | `/api/v1/todos/validate-ev` | Atomically remove negative-EV pending offers |
| **Bet Log** | `GET` | `/api/v1/bets` | List up to 100 recent unarchived bets |
| | `POST` | `/api/v1/bets` | Record a bet you placed and atomically complete any linked `task_id` |
| | `PUT` | `/api/v1/bets/{id}/offer` | Link or unlink a logged bet to an `offer_group` |
| **Daily Offers** | `GET` | `/api/v1/daily-offers` | List today's daily offers (`?pending_only=true`, UK midnight reset) |
| | `PUT` | `/api/v1/bookmakers/{id}/daily-offer` | Save or update a bookmaker's daily offer config |
| | `DELETE` | `/api/v1/bookmakers/{id}/daily-offer` | Remove a bookmaker's daily offer config |
| | `POST` | `/api/v1/daily-offers/{id}/done` | Mark today's daily offer completed |
| | `DELETE` | `/api/v1/daily-offers/{id}/done` | Undo today's completion |
| | `POST` | `/api/v1/daily-offers/{id}/bets` | Add qualifying/free-bet to-dos from a daily offer (and optionally mark done) |
| **Calculators** | `POST` | `/api/v1/calculators` | Run any of the 10 matched-betting calculators in integer pence |

---

## Core Payloads & Examples

### 1. Bookmakers & Balances

```bash
curl -sS https://your-dockodds.example/api/v1/bookmakers \
  -H "Authorization: Bearer dockodds_fb_YOUR_TOKEN"
```

Set a bookmaker balance (`PUT /api/v1/bookmakers/{id}/balance`):

```json
{
  "balance": 62.40,
  "free_bet_balance": 10.00,
  "note": "Checked after settlement"
}
```

Set an exchange balance (`PUT /api/v1/exchanges/{id}/balance`, where `{id}` is `smarkets`, `betfair_ex_uk`, or `matchbook`):

```json
{
  "balance": 450.00,
  "note": "Smarkets balance"
}
```

---

### 2. To-Dos (`GET/POST /api/v1/todos`)

**`POST /api/v1/todos` fields:**

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `book` | string | Yes | Active bookmaker ID or display name (e.g. `"skybet"`, `"Sky Bet"`) |
| `mode` | string | Yes | `"qualifying"` or `"freebet"` |
| `title` | string | No | Custom title (max 200 bytes; auto-generated if omitted) |
| `stake` | number | No | Planned stake (`0.01`–`10000`) |
| `count` | integer | No | Batch count (`1`–`20`, default `1`) |
| `format` | string | No | `"single"` (default) or `"accumulator"` (auto-set when `acca` is provided) |
| `acca` | object | Conditional | Required for accumulators: `{"legs": 3, "min_leg": 1.2, "min_combined": 3.0}` |
| `stake_returned` | boolean | No | Free-bet SR mode (`false` = SNR default) |
| `due` | string | No | ISO date `YYYY-MM-DD` |
| `league` | string | No | Optional league key (e.g. `"soccer_epl"`) |
| `min_odds` / `max_odds` | number | No | Decimal back-odds bounds |
| `max_liability` / `min_liquidity` | number | No | Exchange lay filters |
| `note` | string | No | Offer terms / notes (max 4,000 bytes) |
| `offer_group` | string | No | Group ID (1–64 printable ASCII chars, no spaces) to roll P&L together |
| `offer_label` | string | No | Human-readable offer title (max 200 bytes) |
| `idempotency_key` | string | No | Alternative to `Idempotency-Key` HTTP header |

- Update stake: `PUT /api/v1/todos/{id}/stake` with `{"stake": 20.0}` (or `{"stake": null}` to clear).
- Link offer: `PUT /api/v1/todos/{id}/offer` with `{"offer_group": "my-offer", "offer_label": "Weekend Reload"}`.
- Delete to-do: `DELETE /api/v1/todos/{id}` → `204 No Content`.

---

### 3. Free-Bet To-Do Reminders (`POST /api/v1/free-bets`)

Shortcut for adding 1–20 single free-bet to-do reminders atomically with required `book` and `stake` (records reminders only — never places a bet):

```bash
curl -sS -X POST https://your-dockodds.example/api/v1/free-bets \
  -H "Authorization: Bearer dockodds_fb_YOUR_TOKEN" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: coral-fb-2026-12-27" \
  -d '{
    "book": "Coral",
    "stake": 10,
    "count": 2,
    "title": "Coral weekend free bet",
    "stake_returned": false,
    "due": "2026-12-30",
    "min_odds": 4.0,
    "note": "Valid on football singles"
  }'
```

Returns `201 Created` on first submission (`"duplicate": false`) and `200 OK` (`"duplicate": true`) when the same `Idempotency-Key` is replayed.

---

### 4. Multi-Bet Offers & True EV (`POST /api/v1/offers`, `GET /api/v1/ev`, `POST /api/v1/todos/validate-ev`)

`POST /api/v1/offers` creates linked qualifying + free-bet to-dos under a shared `offer_group`. When `ev_auto_prune` is enabled in Settings and `allow_negative_ev` is `false` (default), offers with negative True EV return `200 OK` with `"skipped_negative_ev": true` and create 0 tasks.

```json
{
  "book": "betfred",
  "title": "Betfred Bet £10 Get £10",
  "qualifying_count": 1,
  "qualifying_stake": 10.0,
  "qualifying_min_odds": 2.0,
  "free_count": 1,
  "free_stake": 10.0,
  "stake_returned": false,
  "due": "2026-12-30",
  "note": "Min odds 2.0",
  "allow_negative_ev": false
}
```

- `GET /api/v1/offers` returns per-offer qualifying P&L, free-bet P&L, net P&L, and open/complete status.
- `GET /api/v1/ev` returns your empirical rates (`qualifying_single`, `qualifying_acca`, `freebet_single_snr`, `freebet_single_sr`, `freebet_acca`) and pending offer EVs.
- `POST /api/v1/todos/validate-ev` removes any negative-EV pending offers atomically and returns the report.

---

### 5. Recording Placed Bets Atomically (`GET/POST /api/v1/bets`)

Records a matched bet that you have already placed manually at your bookmaker and exchange.

```json
{
  "book": "coral",
  "event": "Arsenal v Chelsea",
  "selection": "Arsenal",
  "mode": "qualifying",
  "stake": 10.0,
  "back": 2.10,
  "lay": 2.14,
  "exchange": "smarkets",
  "commission": 2.0,
  "stake_returned": false,
  "task_id": "<OPTIONAL_TODO_ID>",
  "offer_group": "coral-b10g5",
  "offer_label": "Coral Bet £10 Get £5"
}
```

When `task_id` is supplied, DockOdds logs the bet and completes the to-do inside one atomic SQLite transaction.

---

### 6. Daily Offers (`GET /api/v1/daily-offers`, `POST /api/v1/daily-offers/{id}/done|bets`)

- `PUT /api/v1/bookmakers/{id}/daily-offer`: `{"enabled": true, "title": "Wonder Wheel", "kind": "spinner|free_game|daily_offer|price_boost", "url": "https://...", "notes": ""}`.
- `POST /api/v1/daily-offers/{id}/done`: `{"outcome": "done|won_free_bet|added_offer|skipped", "note": ""}`.
- `POST /api/v1/daily-offers/{id}/bets`: `{"qualifying_count": 0, "free_count": 1, "free_stake": 2.0, "mark_done": true, "note": "Won £2 free bet"}`.

---

### 7. Deposits & Withdrawals (`GET/POST /api/v1/deposits`)

```json
{
  "venue_kind": "bookmaker",
  "venue_id": "skybet",
  "direction": "deposit",
  "amount": 50.0,
  "update_balance": true,
  "note": "Weekly club reload"
}
```

`venue_kind` is `"bookmaker"` or `"exchange"`; `direction` is `"deposit"` or `"withdrawal"`.

---

### 8. Calculators (`POST /api/v1/calculators`)

Pass `"calculator"` set to one of:
`standard`, `money_back`, `acca`, `early_payout`, `each_way`, `dutching`, `partial_lay`, `rule4`, `odds_boost`, or `rollover`.

Example (`standard`):
```json
{
  "calculator": "standard",
  "back": 4.0,
  "lay": 4.1,
  "stake": 10.0,
  "commission": 2.0,
  "kind": "freebet_snr",
  "lay_mode": "standard"
}
```

---

## Common Error Codes

| Status | Meaning |
| --- | --- |
| `400 Bad Request` | Invalid stake, odds, count, acca rules, or idempotency key |
| `401 Unauthorized` | Missing or invalid Bearer token |
| `403 Forbidden` | External API is disabled in Settings, or bookmaker is `Gubbed` |
| `404 Not Found` | Unknown bookmaker, exchange, to-do, or bet ID |
| `429 Too Many Requests` | Too many invalid token attempts (wait 60 seconds) |
| `503 Service Unavailable` | External API enabled, but no token has been generated yet |

---

## Support DockOdds

DockOdds is free for personal non-commercial use with zero paywalls. If this API helps you track your matched-betting to-dos and bet log, please consider supporting development via **[GitHub Sponsors](https://github.com/sponsors/DockOdds)**.
