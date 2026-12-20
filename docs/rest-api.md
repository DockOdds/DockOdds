# DockOdds External Free-Bet REST API

DockOdds includes an optional, **off-by-default** REST API (`/api/v1/*`) so external tools—such as scripts, Home Assistant automations, iOS Shortcuts, n8n/Zapier workflows, or browser helpers—can submit free bets directly into your **To-dos** list without using browser session cookies.

---

## 1. Enable & Generate a Bearer Token

The API is **disabled by default** and rejects all requests with `403 Forbidden` until enabled.

1. Open DockOdds and go to **Settings → APIs & Quota → External Free-Bet REST API**.
2. Tick **Enable External Free-Bet REST API** and click **Save API toggle**.
3. Click **Generate token**.
4. Copy the generated Bearer token (`dockodds_fb_...`) immediately—it is displayed **once**.

### Security Design
- **Fail-closed toggle:** disabling the setting in **Settings** immediately blocks all `/api/v1/*` requests (`403 Forbidden`) even if a token exists.
- **Hashed secret storage:** DockOdds never stores the plaintext token. Only its SHA-256 hash is stored inside `/data/private/secrets.sqlite` (`0600` permissions, `secure_delete=ON`).
- **Constant-time verification:** incoming tokens are hashed with SHA-256 and compared in constant time (`subtle::ConstantTimeEq`).
- **Brute-force protection:** after 12 failed authentication attempts within 60 seconds, requests are rate-limited (`429 Too Many Requests`).
- **Instant rotation & revocation:** click **Rotate token** to replace the active token or **Revoke token** to invalidate it immediately.
- **No cookies / CSRF-safe:** `/api/v1/*` only accepts `Authorization: Bearer <token>` and ignores browser session cookies.
- **Transport security:** bind DockOdds behind an HTTPS reverse proxy (e.g. Caddy, Nginx, Tailscale Serve) if calling the API from another machine or network.

---

## 2. Authentication & Common Headers

Every request to `/api/v1/*` must include:

```http
Authorization: Bearer dockodds_fb_<64-hex-characters>
```

For `POST` requests:

```http
Content-Type: application/json
Idempotency-Key: <optional-unique-key>
```

- Maximum request body size: **32 KiB**.
- All responses include `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`.

---

## 3. Endpoints

### `POST /api/v1/free-bets` — Submit One or More Free Bets

Creates between `1` and `20` pending free-bet to-dos atomically in SQLite. Created items appear immediately under **To-dos** and can be opened in **Odds Search** right away.

#### Request Body (JSON)

| Field | Type | Required | Default | Constraints & Notes |
| --- | --- | --- | --- | --- |
| `book` | `string` | **Yes** | — | Bookmaker ID (e.g. `"bet365"`, `"paddypower"`) **or** display name (e.g. `"Paddy Power"`, `"Sky Bet"`), matched case-insensitively against active (non-gubbed) bookmakers. |
| `stake` | `number` | **Yes** | — | Free bet amount in GBP (`0 < stake <= 10000`). |
| `count` | `integer` | No | `1` | Number of identical free bets to add (`1..=20`). When `> 1`, titles are automatically numbered (`— Free bet 1/N`, `2/N`, …). |
| `title` | `string` | No | `"<Bookmaker> £<stake> free bet"` | Custom label (`<= 200` bytes). Blank or omitted uses the auto-generated title. |
| `stake_returned` | `boolean` | No | `false` | `false` for Stake Not Returned (SNR, standard); `true` for Stake Returned (SR). |
| `due` | `string` | No | `null` | Expiry / due date in `YYYY-MM-DD` format (e.g. `"2026-12-25"`). |
| `league` | `string` | No | `null` | Optional configured league key (e.g. `"soccer_epl"`). Omit for any league. |
| `min_odds` | `number` | No | `null` | Optional per-bet minimum decimal back odds (`1.01..=10000`). When omitted, Odds Search falls back to your Settings free-bet min odds. |
| `max_odds` | `number` | No | `null` | Optional per-bet maximum decimal back odds (`1.01..=10000`, `>= min_odds`). When omitted, Odds Search falls back to your Settings free-bet max odds. |
| `note` | `string` | No | `""` | Optional offer notes or terms (`<= 4000` bytes). |
| `idempotency_key` | `string` | No | `null` | Optional deduplication key (`1..=128` printable ASCII characters without spaces). May also be sent as the `Idempotency-Key` HTTP header (body takes precedence if both are set). |

#### Success Responses

- **`201 Created`** — new free bet(s) created (`"duplicate": false`).
- **`200 OK`** — idempotent replay of an already-processed `idempotency_key` (`"duplicate": true`, returns the original created records without adding duplicates).

```json
{
  "duplicate": false,
  "count": 2,
  "free_bets": [
    {
      "id": "b1f2c3d4e5f6a7b8c9d0e1f2a3b4c5d6",
      "book": "paddypower",
      "book_name": "Paddy Power",
      "title": "Weekend promo — Free bet 1/2",
      "stake": 5.0,
      "stake_returned": false,
      "due": "2026-12-25",
      "league": "soccer_epl",
      "min_odds": 4.0,
      "max_odds": 10.0,
      "note": "Submitted via webhook"
    },
    {
      "id": "a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4",
      "book": "paddypower",
      "book_name": "Paddy Power",
      "title": "Weekend promo — Free bet 2/2",
      "stake": 5.0,
      "stake_returned": false,
      "due": "2026-12-25",
      "league": "soccer_epl",
      "min_odds": 4.0,
      "max_odds": 10.0,
      "note": "Submitted via webhook"
    }
  ]
}
```

---

### `GET /api/v1/free-bets` — List Pending Free Bets

Returns all currently pending free-bet to-dos ordered by earliest due date, then title.

#### Response (`200 OK`)

```json
{
  "count": 1,
  "free_bets": [
    {
      "id": "b1f2c3d4e5f6a7b8c9d0e1f2a3b4c5d6",
      "book": "bet365",
      "book_name": "Bet365",
      "title": "Bet365 £10 free bet",
      "stake": 10.0,
      "stake_returned": false,
      "due": "2026-12-20",
      "league": null,
      "min_odds": null,
      "max_odds": null,
      "note": ""
    }
  ]
}
```

---

### `GET /api/v1/bookmakers` — List Active Bookmakers

Returns all non-gubbed (active) bookmakers in your DockOdds workspace so external tools can discover valid `book` IDs and display names.

#### Response (`200 OK`)

```json
{
  "count": 10,
  "bookmakers": [
    { "id": "888sport", "name": "888sport", "category": "prospective" },
    { "id": "bet365", "name": "Bet365", "category": "good" },
    { "id": "paddypower", "name": "Paddy Power", "category": "good" }
  ]
}
```

---

## 4. Error Responses

All errors return JSON in the form `{ "error": "<human-readable message>" }`:

| HTTP Status | Meaning |
| --- | --- |
| `400 Bad Request` | Invalid stake, count (`1..=20`), odds range (`1.01..=10000`, `min <= max`), blocked/gubbed bookmaker, unsupported league key, or malformed idempotency key. |
| `401 Unauthorized` | Missing or invalid `Authorization: Bearer <token>` header. Response includes `WWW-Authenticate: Bearer realm="DockOdds"`. |
| `403 Forbidden` | External Free-Bet REST API is disabled in **Settings → APIs & Quota**. |
| `404 Not Found` | Submitted `book` does not match any saved bookmaker. Call `GET /api/v1/bookmakers` to check valid IDs. |
| `413 Payload Too Large` | Request body exceeds 32 KiB. |
| `422 Unprocessable Entity` | Invalid JSON syntax or wrong field type (e.g. invalid `YYYY-MM-DD` date). |
| `429 Too Many Requests` | Too many failed Bearer token attempts (>12 within 60 seconds). Wait 60 seconds and retry. |
| `503 Service Unavailable` | External API is enabled, but no Bearer token has been generated yet in Settings. |

---

## 5. Examples

### `curl` — Submit a Single Free Bet

```bash
curl -X POST http://127.0.0.1:8080/api/v1/free-bets \
  -H "Authorization: Bearer dockodds_fb_YOUR_TOKEN" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: bet365-2026-12-13-1" \
  -d '{
    "book": "Bet365",
    "stake": 10,
    "title": "Weekend Bet Club free bet",
    "due": "2026-12-20",
    "min_odds": 4.0,
    "max_odds": 10.0,
    "note": "SNR football single"
  }'
```

### `curl` — Submit Multiple Free Bets (e.g. 4 × £5)

```bash
curl -X POST http://127.0.0.1:8080/api/v1/free-bets \
  -H "Authorization: Bearer dockodds_fb_YOUR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "book": "paddypower",
    "stake": 5,
    "count": 4,
    "title": "Bet £10 Get £20",
    "due": "2026-12-25"
  }'
```

### PowerShell (`Invoke-RestMethod`)

```powershell
$headers = @{
  Authorization     = "Bearer dockodds_fb_YOUR_TOKEN"
  "Idempotency-Key" = "skybet-2026-12-13-1"
}
$body = @{
  book     = "Sky Bet"
  stake    = 10
  due      = "2026-12-21"
  min_odds = 4.0
  note     = "Sky Bet Club"
} | ConvertTo-Json

Invoke-RestMethod `
  -Method Post `
  -Uri "http://127.0.0.1:8080/api/v1/free-bets" `
  -Headers $headers `
  -ContentType "application/json" `
  -Body $body
```

### Python (`requests`)

```python
import requests

resp = requests.post(
    "http://127.0.0.1:8080/api/v1/free-bets",
    headers={
        "Authorization": "Bearer dockodds_fb_YOUR_TOKEN",
        "Idempotency-Key": "coral-2026-12-13-1",
    },
    json={
        "book": "coral",
        "stake": 5.0,
        "count": 2,
        "title": "Weekly rewards",
        "due": "2026-12-22",
    },
    timeout=10,
)
resp.raise_for_status()
print(resp.json())
```

### Node.js (`fetch`)

```javascript
const res = await fetch("http://127.0.0.1:8080/api/v1/free-bets", {
  method: "POST",
  headers: {
    "Authorization": "Bearer dockodds_fb_YOUR_TOKEN",
    "Content-Type": "application/json",
    "Idempotency-Key": "wh-2026-12-13-1",
  },
  body: JSON.stringify({
    book: "William Hill",
    stake: 10,
    stake_returned: false,
    due: "2026-12-24",
    note: "Added by automation",
  }),
});
if (!res.ok) throw new Error(await res.text());
console.log(await res.json());
```

### Home Assistant (`rest_command` in `configuration.yaml`)

```yaml
rest_command:
  dockodds_add_free_bet:
    url: "https://your-dockodds-host/api/v1/free-bets"
    method: POST
    headers:
      Authorization: !secret dockodds_bearer_token
      Content-Type: "application/json"
    payload: >
      {
        "book": "{{ book }}",
        "stake": {{ stake }},
        "count": {{ count | default(1) }},
        "title": "{{ title | default('') }}",
        "due": {{ ('"' ~ due ~ '"') if due else 'null' }},
        "note": "{{ note | default('') }}"
      }
```

---

## 6. Agent Endpoints (To-dos, Daily Offers, Account Balances & Bet Logging)

All endpoints below use the same `Authorization: Bearer <token>` header.

### To-dos (`/api/v1/todos`)
- **`GET /api/v1/todos`** — lists all pending To-dos (qualifying and free bets, singles and accas). Optional query parameters: `?book=coral&mode=qualifying` (`qualifying` or `freebet`).
- **`GET /api/v1/todos/{id}`** — returns one pending To-do with full conditions (`format`, `acca`, `min_odds`, `max_odds`, `stake`, `stake_returned`, `due`, `note`).
- **`POST /api/v1/todos`** — creates 1–20 qualifying or free-bet To-dos (Single or Accumulator) atomically. Supports `Idempotency-Key`.
  ```json
  {
    "book": "coral",
    "mode": "qualifying",
    "title": "Coral Weekend Acca",
    "stake": 10.0,
    "format": "accumulator",
    "acca": { "legs": 4, "min_leg": 1.2, "min_combined": 3.0 }
  }
  ```
- **`DELETE /api/v1/todos/{id}`** — removes a pending To-do (`204 No Content`).
- **`PUT /api/v1/todos/{id}/stake`** — updates (or clears with `null`) the planned stake on a pending To-do (`{ "stake": 5.0 }`). Immediately reflected in True EV calculations and Odds Search.
- **`PUT /api/v1/todos/{id}/offer`** — links a pending To-do to a shared offer (`{ "offer_group": "coral-weekend", "offer_label": "Coral Bet £10 Get £5" }`).

### Linked Offers, Profit Per Offer & True EV Validation (`/api/v1/offers`, `/api/v1/ev`)
- **`POST /api/v1/offers`** — creates linked Qualifying + Free Bet To-dos sharing one `offer_group` and `offer_label` in one atomic call. Automatically computes **True Expected Value** from your historical qualifying loss and free-bet retention rates by bet type (Single vs Acca, SNR vs SR): if the offer's True EV is `<= £0.00`, it returns `200 OK` with `"skipped_negative_ev": true, "count": 0, "ev": { ... }` without adding any To-dos (pass `"allow_negative_ev": true` only if you want to override).
  ```json
  {
    "book": "coral",
    "title": "Coral Bet £10 Get £5",
    "qualifying_count": 1,
    "qualifying_stake": 10.0,
    "qualifying_min_odds": 1.5,
    "free_count": 1,
    "free_stake": 5.0
  }
  ```
- **`GET /api/v1/offers`** — returns per-offer profit rollups combining qualifying P&L + free-bet P&L (`qualifying_profit`, `freebet_profit`, `net_profit`, `pending_todos`, `status: "complete" | "in_progress" | "open"`, plus `total_net` and `avg_completed_profit`).
- **`GET /api/v1/ev`** — returns your personal empirical qualifying loss & free-bet extraction rates by bet type (`qualifying_single`, `qualifying_acca`, `freebet_single_snr`, `freebet_single_sr`, `freebet_acca`) plus the live True EV for every pending linked offer.
- **`POST /api/v1/todos/validate-ev`** — evaluates all pending linked To-dos against your historical EV rates and atomically deletes any offer whose True EV is negative (`<= £0.00`), returning `{ "rates", "evaluated_offers", "removed_offers", "removed_tasks", "offers" }`.
- **`PUT /api/v1/bets/{id}/offer`** — links an already-logged qualifying or free bet to an `offer_group` + `offer_label` so its P&L rolls into that offer.

### Bookmaker & Exchange Balances and Deposits (`/api/v1/balances`, `/api/v1/deposits`)
- **`GET /api/v1/balances`** — lists recorded balances across all bookmakers plus `total_balance` and `total_free_bet_balance`.
- **`GET /api/v1/bookmakers/{id}/balance`** — returns one bookmaker's recorded balance (accepts ID or display name).
- **`PUT /api/v1/bookmakers/{id}/balance`** — logs how much is in a bookmaker account:
  ```json
  { "balance": 64.50, "free_bet_balance": 10.0, "note": "After settlement" }
  ```
- **`PUT /api/v1/exchanges/{id}/balance`** — sets a lay exchange cash balance (`smarkets`, `betfair_ex_uk`, or `matchbook`):
  ```json
  { "balance": 250.0, "note": "Smarkets lay float" }
  ```
- **`GET /api/v1/deposits`** — returns exchange balances (Smarkets, Betfair Exchange, Matchbook), bookmaker balances, net deposits per venue, official cashier URLs, and the latest 50 deposit/withdrawal transactions.
- **`POST /api/v1/deposits`** — atomically records a deposit or withdrawal for any bookmaker or exchange (`"venue_kind": "bookmaker" | "exchange"`, `"direction": "deposit" | "withdrawal"`) and adjusts that venue's cash balance:
  ```json
  { "venue_kind": "exchange", "venue_id": "smarkets", "direction": "deposit", "amount": 50.0, "note": "Weekend top-up" }
  ```
- **`DELETE /api/v1/deposits/{id}`** — removes a deposit/withdrawal log entry and reverses its balance adjustment (`204 No Content`).

### Daily Spinners & Daily Offers (`/api/v1/daily-offers`)
- **`GET /api/v1/daily-offers`** — lists all configured daily spinners, free-to-play games, and daily offers for active (non-gubbed) bookmakers with today's UK completion status (`date`, `total`, `done_today`, `remaining_today`, `items`). Pass `?pending_only=true` to return only offers still left to action today.
- **`PUT /api/v1/bookmakers/{id}/daily-offer`** — configures or updates a bookmaker's daily spinner/offer (accepts bookmaker ID or display name):
  ```json
  {
    "enabled": true,
    "title": "Rewards Grabber",
    "kind": "spinner",
    "url": "https://promo.coral.co.uk/en/promo/p/rewards-grabber",
    "notes": "Free daily claw machine — resets midnight UK"
  }
  ```
  Valid `kind` values: `"spinner"`, `"free_game"`, `"daily_offer"`, `"price_boost"`.
- **`DELETE /api/v1/bookmakers/{id}/daily-offer`** — removes a bookmaker's daily offer config (`204 No Content`).
- **`POST /api/v1/daily-offers/{id}/done`** — marks today's UK daily offer as completed (`{ "outcome": "done" | "won_free_bet" | "added_offer" | "skipped", "note": "..." }`).
- **`DELETE /api/v1/daily-offers/{id}/done`** — clears today's completion mark (`204 No Content`).
- **`POST /api/v1/daily-offers/{id}/bets`** — atomically adds grouped qualifying and/or free-bet To-dos (validated against your True EV model) AND marks today's daily offer as done:
  ```json
  {
    "qualifying_count": 0,
    "free_count": 1,
    "free_stake": 5.0,
    "note": "Won £5 free bet on daily spinner"
  }
  ```

### Bet Logging (`/api/v1/bets`)
- **`GET /api/v1/bets`** — lists up to 100 recent unarchived bets.
- **`POST /api/v1/bets`** — logs a matched bet and atomically completes any linked `task_id` To-do inside one SQLite transaction (defaults `exchange` and `commission` to your workspace Settings when omitted; supports `Idempotency-Key` header for safe retries):
  ```json
  {
    "book": "coral",
    "event": "Arsenal v Chelsea",
    "selection": "Arsenal",
    "mode": "qualifying",
    "stake": 10.0,
    "back": 2.0,
    "lay": 2.04,
    "task_id": "<optional-todo-id>"
  }
  ```

---

## 7. Workspace Settings Endpoints (Internal Web UI)

For reference, the Settings UI manages the External API using standard workspace-authenticated routes (session cookie + `x-matched-better: web`):

| Method & Path | Purpose |
| --- | --- |
| `PUT /api/settings/external-api` | Body `{ "enabled": true \| false }` — enables or disables `/api/v1/*`. |
| `POST /api/settings/external-api/token` | Generates (or rotates) the Bearer token, stores its SHA-256 hash, and returns `{ "token": "dockodds_fb_..." }` once. |
| `DELETE /api/settings/external-api/token` | Revokes the stored Bearer token immediately. |
