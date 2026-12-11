import json
import os
import sqlite3
from datetime import UTC, datetime, timedelta


NOW = datetime.now(UTC).replace(microsecond=0)


def firm(key, market, price, updated, size=None):
    return {
        "key": key,
        "last_update": updated.isoformat(),
        "markets": [{
            "key": market,
            "outcomes": [{"name": "Home", "price": price, "bet_limit": size}],
        }],
    }


def fixture(key, size, age_hours=0, back=3.1, book="coral", back_age_hours=0):
    return {
        "id": key,
        "home_team": "Home",
        "away_team": key.capitalize(),
        "commence_time": (NOW + timedelta(hours=2)).isoformat(),
        "bookmakers": [
            firm(book, "h2h", back, NOW - timedelta(hours=back_age_hours)),
            firm("smarkets", "h2h_lay", 3.2, NOW - timedelta(hours=age_hours), size),
        ],
    }


def seed():
    # The app creates the volume with this UID and GID.
    os.setgid(10001)
    os.setuid(10001)
    rows = [
        ("ledger", "compacted", {
            "native": {"net_pence": 300, "count": 1},
            "legacy": {"net_pence": -100, "count": 1},
        }),
        ("book", "coral", {"name": "Coral", "feed": "coral", "status": "known"}),
        ("book", "other", {"name": "Other Book", "feed": "other", "status": "known"}),
        ("book", "expired", {"name": "Expired Book", "feed": "expired", "status": "known"}),
        ("book", "gubbed", {"name": "Gubbed Book", "feed": "gubbed", "status": "blocked"}),
        ("book", "prospect", {"name": "Prospect Book", "status": "prospect"}),
        ("offer", "offer-1", {
            "title": "Test offer", "book": "coral", "terms": "Back odds of at least 3.0.",
            "confirmed": True, "expiry": (NOW + timedelta(days=1)).date().isoformat(),
        }),
        ("task", "todo-1", {
            "title": "Test to-do", "book": "coral", "mode": "freebet", "stake": 10,
            "plan": {"offer_id": "offer-1", "league": "soccer_epl", "filters": {
                "min_back": 3.0, "min_liquidity": 10,
            }},
        }),
        ("odds", "soccer_epl/coral/smarkets", {
            "fetched_at": NOW.isoformat(),
            "events": [
                fixture("ready", 25), fixture("old", 25, age_hours=7), fixture("thin", 2),
                fixture("unknown", None), fixture("short", 40, back=2.5),
            ],
        }),
        ("odds", "soccer_epl/other/smarkets", {
            "fetched_at": NOW.isoformat(), "events": [fixture("second", 40, book="other")],
        }),
        ("odds", "soccer_epl/expired/smarkets", {
            "fetched_at": NOW.isoformat(), "events": [fixture("stale-back", 40, book="expired", back_age_hours=7)],
        }),
    ]
    with sqlite3.connect("/data/matchedbetter.sqlite") as db:
        db.execute("""CREATE TABLE IF NOT EXISTS records(
            kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(kind,id)
        )""")
        db.executemany("INSERT INTO records VALUES (?,?,?)", [
            (kind, key, json.dumps(value)) for kind, key, value in rows
        ])


if __name__ == "__main__":
    seed()
