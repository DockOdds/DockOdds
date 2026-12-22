# Exporting & Importing DockOdds Data (and Converting External Bet Logs)

DockOdds lets you back up and restore your entire workspace as JSON, export your bet log as a standard spreadsheet CSV, and import bets converted from other matched-betting trackers (such as **OddsMonkey**, **Outplayed / Profit Accumulator**, **Profit Squad**, **Ultimatcher**, or personal Excel / Google Sheets logs).

---

## 1. Exporting & Importing in the Web UI

Open **Settings → Bet Log & Data → Export & import data**:

1. **Export full workspace (`.json`)** — downloads `dockodds-export-YYYY-MM-DD.json` containing all portable workspace data:
   - Bookmakers (Good / Prospective / Gubbed, feed mappings, sister-firm links)
   - Bookmaker & exchange cash/free-bet balances
   - Welcome offers & daily offers (configs and completion logs)
   - Deposit & withdrawal ledger
   - Open To-dos, Weekly Bet Clubs, and saved offers
   - Bet log (open and settled singles/accas) + compacted historical carried-forward totals
   - Workspace preferences (matching defaults, EV rates, sports catalog, appearance theme, retention settings)
2. **Export bet log (`.csv`)** — downloads `dockodds-bets-YYYY-MM-DD.csv` in RFC-4180 CSV format for Excel, Google Sheets, or archiving.
3. **Import from file (`.json` or `.csv`)**:
   - **JSON (`merge` mode, default):** Safely upserts records by ID without removing unrelated existing data.
   - **JSON (`replace` mode):** Full workspace restore inside a single atomic SQLite transaction (prompts for confirmation first).
   - **CSV:** Always merges safely, auto-creates any missing bookmakers as `Good`, and deduplicates rows deterministically so re-importing the same CSV never creates duplicate bets.

### Security & Secrets Boundary

Exports **never** include anything from `secrets.sqlite`:
- Workspace password hash
- Odds provider API keys (`The Odds API`, `OddsPapi`)
- Email IMAP App Password
- External REST API Bearer token hash

Likewise, ephemeral cached odds snapshots, monthly API quota counters, and scanned inbox previews are excluded. When importing `settings.default`, DockOdds also preserves the destination instance's existing `external_api_enabled` setting so a backup file cannot silently expose the External API.

---

## 2. HTTP Endpoints (Session-Authenticated)

All endpoints require a signed-in browser session (and header `x-matched-better: web` on `POST`). Import endpoints enforce a **4 MiB** request limit and a **10,000-record** limit per section/CSV.

| Endpoint | Method | Purpose |
| --- | --- | --- |
| `/api/data/export` | `GET` | Download full `dockodds.export.v1` JSON archive |
| `/api/data/export/bets.csv` | `GET` | Download bet log as RFC-4180 CSV |
| `/api/data/import?mode=merge\|replace` | `POST` | Import full or partial `dockodds.export.v1` JSON (`Content-Type: application/json`) |
| `/api/data/import/bets-csv` | `POST` | Import DockOdds Bet Log CSV (`Content-Type: text/csv; charset=utf-8`) |

---

## 3. DockOdds Bet Log CSV Format

This is the easiest format to target when migrating from another matched-betting tracker or spreadsheet.

### Columns (header row)

```csv
id,date,bookmaker,event,selection,bet_type,stake,back_odds,lay_odds,exchange,commission_pct,stake_returned,profit,status,offer_group,offer_label
```

Only **`date`** and **`bookmaker`** are strictly required; every other column is optional (though settled rows need either `profit` or `stake` + `back_odds` + `lay_odds` so DockOdds can compute profit). Column matching is case-insensitive and ignores spaces/underscores.

| Column | Accepted Aliases | Required | Accepted Values & Notes |
| --- | --- | --- | --- |
| `id` | `bet_id` | No | Optional 32-char hex ID (from a previous DockOdds export). When omitted, DockOdds generates a deterministic SHA-256 fingerprint so re-importing the same CSV updates in place without duplicates. |
| `date` | `logged_at`, `placed_at`, `datetime`, `timestamp` | **Yes** | `YYYY-MM-DD`, `DD/MM/YYYY`, `DD-MM-YYYY`, `YYYY-MM-DD HH:MM:SS`, or RFC-3339 (`2026-12-20T14:30:00Z`). |
| `bookmaker` | `book`, `bookie` | **Yes** | Display name or ID (e.g. `Sky Bet`, `skybet`, `Paddy Power`, `Coral`). Existing bookmakers are matched case-insensitively; unknown bookmakers are created automatically as `Good`. |
| `event` | `match`, `fixture` | No | Event name, up to 200 characters (e.g. `Arsenal v Chelsea`). |
| `selection` | `bet`, `pick`, `outcome` | No | Market selection, up to 150 characters (e.g. `Arsenal`, `Over 2.5 Goals`). |
| `bet_type` | `mode`, `type` | No | `qualifying` (`qualifier`, `normal`, `standard`), `freebet` (`free bet`, `snr`, `free bet (snr)`, `sr`, `free bet (sr)`), or `manual` (`mug`, `casino`, `refund`, `bonus`, `other`). Defaults to `qualifying`. |
| `stake` | `back_stake`, `amount` | No* | Positive number `0.01`–`10000` (currency symbols like `£`, `€`, `$` and commas are stripped automatically). |
| `back_odds` | `back` | No* | Decimal back odds `1.0001`–`10000`. |
| `lay_odds` | `lay` | No* | Decimal lay odds `1.0001`–`10000`. |
| `exchange` | `lay_exchange` | No | `smarkets`, `betfair_ex_uk` (`betfair`, `Betfair Exchange`), or `matchbook`. Defaults to your Settings exchange. |
| `commission_pct` | `commission`, `exchange_commission` | No | Percentage `0`–`99.99` (trailing `%` stripped, e.g. `2` or `2%`). Defaults to the exchange default (`2%` Smarkets/Matchbook, `5%` Betfair). |
| `stake_returned` | `sr` | No | `true`/`yes`/`1`/`sr` or `false`/`no`/`0`/`snr`. Auto-set to `true` when `bet_type` contains `(SR)` or `Stake Returned`. |
| `profit` | `net_profit`, `pnl`, `net` | No* | Realised (or expected) net profit in pounds (e.g. `-0.39`, `£7.52`, `+12.40`). If blank and `stake` + `back_odds` + `lay_odds` are given, DockOdds calculates expected profit automatically. |
| `status` | `settled` | No | `settled` or `open` (`unsettled`, `pending`). Defaults to `settled` when `profit` is provided, or `open` when `profit` is blank on a matched bet. |
| `offer_group` | `offer_id` | No | Optional offer link ID (`1`–`64` printable ASCII chars without spaces, e.g. `skybet-club-w51`) to roll qualifying + free-bet P&L together. |
| `offer_label` | `offer`, `promo` | No | Human-readable offer title (up to 200 chars, e.g. `Sky Bet Club`). |

### Example DockOdds CSV

```csv
date,bookmaker,event,selection,bet_type,stake,back_odds,lay_odds,exchange,commission_pct,stake_returned,profit,status,offer_group,offer_label
2026-12-19,Sky Bet,Arsenal v Chelsea,Arsenal,qualifying,10.00,2.00,2.04,smarkets,2,false,-0.39,settled,sky-club-2026-w51,Sky Bet Club
2026-12-20,Sky Bet,Liverpool v Spurs,Liverpool,freebet,5.00,5.00,5.20,smarkets,2,false,3.76,settled,sky-club-2026-w51,Sky Bet Club
2026-12-21,Coral,Man City v Villa,Man City,qualifying,10.00,1.85,1.88,betfair_ex_uk,5,false,,open,,Weekend Reload
```

---

## 4. DockOdds Workspace JSON Format (`dockodds.export.v1`)

The JSON export wraps every section under `data`. Every section inside `data` is optional on import, so a converted script can import **only** `bets` (or `books` + `bets`) using `"mode": "merge"`.

### Minimal Bets-Only JSON Example

```json
{
  "format": "dockodds.export.v1",
  "exported_at": "2026-12-21T12:00:00Z",
  "app_version": "1.0.0",
  "data": {
    "bets": [
      {
        "id": "00000000000000000000000000000001",
        "value": {
          "book": "skybet",
          "event": "Arsenal v Chelsea",
          "selection": "Arsenal",
          "mode": "qualifying",
          "logged_at": "2026-12-19T14:00:00Z",
          "expected_pence": -39,
          "prices": {
            "back": 2.0,
            "lay": 2.04,
            "stake": 10.0,
            "mode": "qualifying",
            "stake_returned": false,
            "commission": 2.0
          },
          "exchange": "smarkets",
          "offer_group": "sky-club-2026-w51",
          "offer_label": "Sky Bet Club",
          "settlement": {
            "net_pence": -39,
            "date": "2026-12-19"
          }
        }
      }
    ]
  }
}
```

> **Tip:** All money totals in JSON (`expected_pence`, `net_pence`, `balance_pence`, `amount_pence`) use **signed integer pence (`£1.00 = 100`)** to avoid floating-point rounding drift. If you are converting from another tracker, targeting **DockOdds CSV** is usually simpler because DockOdds converts decimal pounds (`£7.52` → `752`) and auto-creates bookmakers for you.

---

## 5. Converting Exports from Other Matched Betting Trackers

### A. OddsMonkey Profit Tracker CSV

In OddsMonkey, open **Profit Tracker → Export CSV**. Map columns as follows:

| OddsMonkey Column | DockOdds CSV Column | Conversion Notes |
| --- | --- | --- |
| `Date` / `Event Date` | `date` | `DD/MM/YYYY` works directly in DockOdds CSV |
| `Bookmaker` | `bookmaker` | Direct copy (e.g. `Sky Bet`, `Bet365`, `William Hill`) |
| `Event` | `event` | Direct copy |
| `Bet` / `Selection` | `selection` | Direct copy |
| `Type` / `Bet Type` | `bet_type` | `Normal` / `Qualifying` → `qualifying`; `Free Bet (SNR)` → `freebet` (`stake_returned=false`); `Free Bet (SR)` → `freebet` (`stake_returned=true`); `Casino` / `Other` → `manual` |
| `Back Stake` | `stake` | Currency symbols stripped automatically |
| `Back Odds` | `back_odds` | Direct copy |
| `Lay Odds` | `lay_odds` | Direct copy |
| `Exchange` | `exchange` | `Smarkets` → `smarkets`; `Betfair` → `betfair_ex_uk`; `Matchbook` → `matchbook` |
| `Lay Commission` | `commission_pct` | `2%` or `2` both work |
| `Profit` / `Actual Profit` | `profit` | Prefer actual settled profit; fall back to `Expected Profit` for open bets |
| `Settled` / `Status` | `status` | `Yes` / `Settled` → `settled`; `No` / `Open` → `open` |
| `Offer` / `Notes` | `offer_label` | Optional — keeps offer context visible in Bet Log |

### B. Outplayed (formerly Profit Accumulator) Profit Tracker CSV

In Outplayed, export your **Profit Tracker** table to CSV:

| Outplayed Column | DockOdds CSV Column | Conversion Notes |
| --- | --- | --- |
| `Date` | `date` | `DD/MM/YYYY` or `YYYY-MM-DD` works directly |
| `Bookmaker` | `bookmaker` | Direct copy |
| `Event` / `Description` | `event` | Direct copy |
| `Selection` | `selection` | Direct copy (or leave blank if combined in `Description`) |
| `Bet Type` | `bet_type` | `Qualifying` / `Normal` → `qualifying`; `SNR` / `Free Bet` → `freebet`; `SR` → `freebet` + `stake_returned=true`; `Casino` / `Refund` → `manual` |
| `Stake` | `stake` | Direct copy |
| `Back Odds` | `back_odds` | Direct copy |
| `Lay Odds` | `lay_odds` | Direct copy |
| `Exchange` | `exchange` | `Smarkets`, `Betfair`, or `Matchbook` |
| `Commission` | `commission_pct` | Direct copy |
| `Profit/Loss` / `Net Profit` | `profit` | Direct copy |
| `Status` | `status` | `Settled` / `Won` / `Lost` → `settled`; `Open` / `Unsettled` → `open` |

### C. Profit Squad / Ultimatcher / Personal Spreadsheets (Excel & Google Sheets)

If you track bets in **Ultimatcher**, **Profit Squad**, or a custom Excel / Google Sheets workbook:

1. Create a new sheet with the header row:
   `date,bookmaker,event,selection,bet_type,stake,back_odds,lay_odds,exchange,commission_pct,stake_returned,profit,status,offer_group,offer_label`
2. Link each column from your existing sheet (for example, in Excel/Sheets map your Bet Type cell with `=IF(ISNUMBER(SEARCH("SNR",E2)),"freebet",IF(ISNUMBER(SEARCH("SR",E2)),"freebet","qualifying"))` and `stake_returned` with `=IF(AND(ISNUMBER(SEARCH("SR",E2)),NOT(ISNUMBER(SEARCH("SNR",E2)))),"true","false")`).
3. Ensure `profit` holds the **combined net profit** (Bookmaker P&L + Exchange P&L after commission). If your sheet stores Bookmaker P&L and Exchange P&L in separate columns (`J` and `K`), set `profit` to `=ROUND(J2+K2, 2)`.
4. **File → Download → Comma Separated Values (`.csv`)** and upload in **Settings → Bet Log & Data → Import from file**.

### D. Smarkets & Betfair Exchange Account Statements

Exchange CSV statements only show the **lay side** (they do not include your bookmaker name or bookmaker back odds/payout). To convert exchange history into DockOdds:

1. Match each exchange row with its corresponding bookmaker bet (by event/date) to get `bookmaker`, `back_odds`, `stake`, and bookmaker P&L.
2. Compute combined `profit = bookmaker_net + exchange_net` (or leave `profit` blank on matched bets and supply `stake`, `back_odds`, `lay_odds`, `commission_pct` so DockOdds calculates expected profit).
3. For standalone exchange-only entries (e.g. adjustments or untracked trades), set `bet_type` to `manual`, `bookmaker` to `Smarkets` (or `Betfair Exchange`), `status` to `settled`, and `profit` to the realised exchange P&L.

---

## 6. Ready-to-Run Python Converter Script (Zero Dependencies)

Save the script below as `convert_to_dockodds.py` and run it with Python 3 (standard library only):

```bash
# Convert an OddsMonkey CSV export into DockOdds CSV
python3 convert_to_dockodds.py --preset oddsmonkey oddsmonkey_export.csv dockodds_bets.csv

# Convert an Outplayed / Profit Accumulator CSV export
python3 convert_to_dockodds.py --preset outplayed outplayed_export.csv dockodds_bets.csv

# Convert a generic spreadsheet CSV (auto-detects common column names)
python3 convert_to_dockodds.py --preset generic my_spreadsheet.csv dockodds_bets.csv
```

Then upload `dockodds_bets.csv` in **Settings → Bet Log & Data → Import from file**.

```python
#!/usr/bin/env python3
"""Convert OddsMonkey, Outplayed, Profit Squad, or spreadsheet CSVs into DockOdds CSV."""

import argparse
import csv
import sys
from pathlib import Path

DOCKODDS_HEADERS = [
    "date", "bookmaker", "event", "selection", "bet_type",
    "stake", "back_odds", "lay_odds", "exchange", "commission_pct",
    "stake_returned", "profit", "status", "offer_group", "offer_label",
]

PRESETS = {
    "oddsmonkey": {
        "date": ["Date", "Event Date", "Date Placed"],
        "bookmaker": ["Bookmaker", "Bookie"],
        "event": ["Event", "Match"],
        "selection": ["Bet", "Selection"],
        "bet_type": ["Type", "Bet Type"],
        "stake": ["Back Stake", "Stake"],
        "back_odds": ["Back Odds"],
        "lay_odds": ["Lay Odds"],
        "exchange": ["Exchange"],
        "commission_pct": ["Lay Commission", "Commission"],
        "profit": ["Actual Profit", "Profit", "Expected Profit"],
        "status": ["Settled", "Status"],
        "offer_label": ["Offer", "Notes"],
    },
    "outplayed": {
        "date": ["Date", "Date Placed"],
        "bookmaker": ["Bookmaker"],
        "event": ["Event", "Description"],
        "selection": ["Selection", "Bet"],
        "bet_type": ["Bet Type", "Type"],
        "stake": ["Stake", "Back Stake"],
        "back_odds": ["Back Odds"],
        "lay_odds": ["Lay Odds"],
        "exchange": ["Exchange"],
        "commission_pct": ["Commission", "Lay Commission"],
        "profit": ["Profit/Loss", "Net Profit", "Profit"],
        "status": ["Status", "Settled"],
        "offer_label": ["Offer", "Notes"],
    },
    "generic": {
        "date": ["date", "Date", "Date Placed", "Event Date", "Timestamp"],
        "bookmaker": ["bookmaker", "Bookmaker", "Bookie", "Book"],
        "event": ["event", "Event", "Match", "Fixture", "Description"],
        "selection": ["selection", "Selection", "Bet", "Pick"],
        "bet_type": ["bet_type", "Bet Type", "Type", "Mode"],
        "stake": ["stake", "Stake", "Back Stake", "Amount"],
        "back_odds": ["back_odds", "Back Odds", "Back"],
        "lay_odds": ["lay_odds", "Lay Odds", "Lay"],
        "exchange": ["exchange", "Exchange", "Lay Exchange"],
        "commission_pct": ["commission_pct", "Commission", "Lay Commission"],
        "profit": ["profit", "Actual Profit", "Net Profit", "Profit/Loss", "Profit", "PnL"],
        "status": ["status", "Status", "Settled"],
        "offer_group": ["offer_group", "Offer Group", "Offer ID"],
        "offer_label": ["offer_label", "Offer", "Promo", "Notes"],
    },
}


def pick(row: dict, candidates: list[str]) -> str:
    lower_map = {k.strip().lower(): (v or "").strip() for k, v in row.items() if k}
    for name in candidates:
        val = lower_map.get(name.strip().lower(), "")
        if val:
            return val
    return ""


def map_bet_type(raw: str) -> tuple[str, str]:
    low = raw.strip().lower()
    if "sr" in low and "snr" not in low or ("stake returned" in low and "not" not in low):
        return ("freebet", "true")
    if "free" in low or "snr" in low:
        return ("freebet", "false")
    if any(word in low for word in ("manual", "casino", "mug", "refund", "bonus", "other")):
        return ("manual", "false")
    return ("qualifying", "false")


def map_status(raw: str, has_profit: bool) -> str:
    low = raw.strip().lower()
    if low in ("open", "unsettled", "pending", "no", "false", "0"):
        return "open"
    if low in ("settled", "yes", "true", "1", "won", "lost", "complete", "completed"):
        return "settled"
    return "settled" if has_profit else "open"


def convert(preset_name: str, src: Path, dst: Path) -> int:
    mapping = PRESETS[preset_name]
    count = 0
    with src.open("r", encoding="utf-8-sig", newline="") as fin, dst.open(
        "w", encoding="utf-8", newline=""
    ) as fout:
        reader = csv.DictReader(fin)
        writer = csv.DictWriter(fout, fieldnames=DOCKODDS_HEADERS)
        writer.writeheader()
        for row in reader:
            date_val = pick(row, mapping.get("date", []))
            book_val = pick(row, mapping.get("bookmaker", []))
            if not date_val or not book_val:
                continue
            bet_type, sr = map_bet_type(pick(row, mapping.get("bet_type", [])))
            profit_val = pick(row, mapping.get("profit", []))
            status_val = map_status(pick(row, mapping.get("status", [])), bool(profit_val))
            writer.writerow({
                "date": date_val,
                "bookmaker": book_val,
                "event": pick(row, mapping.get("event", [])),
                "selection": pick(row, mapping.get("selection", [])),
                "bet_type": bet_type,
                "stake": pick(row, mapping.get("stake", [])),
                "back_odds": pick(row, mapping.get("back_odds", [])),
                "lay_odds": pick(row, mapping.get("lay_odds", [])),
                "exchange": pick(row, mapping.get("exchange", [])),
                "commission_pct": pick(row, mapping.get("commission_pct", [])),
                "stake_returned": sr,
                "profit": profit_val,
                "status": status_val,
                "offer_group": pick(row, mapping.get("offer_group", [])),
                "offer_label": pick(row, mapping.get("offer_label", [])),
            })
            count += 1
    return count


def main() -> int:
    parser = argparse.ArgumentParser(description="Convert external bet log CSVs to DockOdds CSV.")
    parser.add_argument("--preset", choices=sorted(PRESETS), default="generic")
    parser.add_argument("input_csv", type=Path)
    parser.add_argument("output_csv", type=Path)
    args = parser.parse_args()
    written = convert(args.preset, args.input_csv, args.output_csv)
    print(f"Converted {written} bets -> {args.output_csv}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
```
