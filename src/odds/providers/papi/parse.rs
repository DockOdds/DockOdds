//! ============================================================================
//! Module:      crate::odds::providers::papi::parse
//! Purpose:     OddsPapi v4 fixture and lay-ladder JSON parser.
//! Details:     Filters active pre-match Premier League 1X2 fixtures, extracts
//!              best back/lay prices and lay limits, and rejects malformed payloads.
//! ============================================================================

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{
    odds::cache::{Event, Firm, Market, Outcome},
    server::{Error, Result},
};

/// Parses an OddsPapi v4 `/odds-by-tournaments` payload into normalised `Event` records.
pub fn events(body: &Value, venue: &str, mapped: &str, lay: bool) -> Result<Vec<Event>> {
    let rows = if let Some(rows) = body.as_array() {
        rows.as_slice()
    } else if body.get("fixtureId").is_some() {
        std::slice::from_ref(body)
    } else {
        return Err(Error::bad("OddsPapi returned an unreadable fixture list."));
    };
    Ok(rows
        .iter()
        .filter_map(|row| event(row, venue, mapped, lay))
        .collect())
}

fn event(row: &Value, venue: &str, mapped: &str, lay: bool) -> Option<Event> {
    if row["sportId"] != 10
        || row["tournamentId"] != 17
        || row["statusId"] != 0
        || !row["trueStartTime"].is_null()
    {
        return None;
    }
    let id = row["fixtureId"].as_str()?;
    let home = row["participant1Name"].as_str()?;
    let away = row["participant2Name"].as_str()?;
    let start = time(&row["startTime"])?;
    let book = &row["bookmakerOdds"][venue];
    let market = &book["markets"]["101"];
    if book["bookmakerIsActive"] == false
        || book["suspended"] == true
        || market["marketActive"] == false
    {
        return None;
    }
    let outcomes = [("101", home), ("102", "Draw"), ("103", away)]
        .into_iter()
        .filter_map(|(id, name)| quote(&market["outcomes"][id]["players"]["0"], name, lay))
        .collect::<Vec<_>>();
    if outcomes.is_empty() {
        return None;
    }
    Some(Event {
        id: format!("oddspapi:{id}"),
        home_team: home.into(),
        away_team: away.into(),
        commence_time: start,
        bookmakers: vec![Firm {
            key: mapped.into(),
            last_update: None,
            link: None,
            markets: vec![Market {
                key: if lay { "h2h_lay" } else { "h2h" }.into(),
                last_update: None,
                link: None,
                outcomes,
            }],
        }],
    })
}

fn quote(player: &Value, name: &str, lay: bool) -> Option<Outcome> {
    if player["active"] != true {
        return None;
    }
    let (price, bet_limit) = if lay {
        best_lay(&player["exchangeMeta"])?
    } else {
        (price(&player["price"])?, None)
    };
    let last_update = time(&player["bookmakerChangedAt"]).or_else(|| time(&player["changedAt"]));
    Some(Outcome {
        name: name.into(),
        price,
        last_update,
        bet_limit,
        link: None,
    })
}

fn best_lay(ladder: &Value) -> Option<(f64, Option<f64>)> {
    ladder
        .get("availableToLay")
        .unwrap_or(&ladder["lay"])
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let price = price(&entry["price"])?;
            let size = entry["size"].as_f64().filter(|size| *size > 0.0);
            (size.is_some() || entry.get("size").is_none()).then_some((price, size))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

fn time(value: &Value) -> Option<DateTime<Utc>> {
    value.as_str()?.parse().ok()
}

fn price(value: &Value) -> Option<f64> {
    value.as_f64().filter(|price| *price > 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_active_epl_lay_ladder_and_skips_inactive_or_other_fixtures() {
        let payload = json!([
            {
                "fixtureId": "fx-1",
                "sportId": 10,
                "tournamentId": 17,
                "statusId": 0,
                "trueStartTime": null,
                "participant1Name": "Arsenal",
                "participant2Name": "Chelsea",
                "startTime": "2026-12-12T15:00:00Z",
                "bookmakerOdds": {
                    "smarkets": {
                        "bookmakerIsActive": true,
                        "suspended": false,
                        "markets": {
                            "101": {
                                "marketActive": true,
                                "outcomes": {
                                    "101": {
                                        "players": {
                                            "0": {
                                                "active": true,
                                                "bookmakerChangedAt": "2026-12-11T12:00:00Z",
                                                "exchangeMeta": {
                                                    "availableToLay": [
                                                        { "price": 2.4, "size": 50.0 },
                                                        { "price": 2.1, "size": 0.0 },
                                                        { "price": 2.25, "size": 18.5 }
                                                    ]
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
            {
                "fixtureId": "fx-wrong-league",
                "sportId": 10,
                "tournamentId": 99,
                "statusId": 0,
                "trueStartTime": null,
                "participant1Name": "A",
                "participant2Name": "B",
                "startTime": "2026-12-12T15:00:00Z",
                "bookmakerOdds": {}
            },
            {
                "fixtureId": "fx-started",
                "sportId": 10,
                "tournamentId": 17,
                "statusId": 0,
                "trueStartTime": "2026-12-11T15:00:00Z",
                "participant1Name": "A",
                "participant2Name": "B",
                "startTime": "2026-12-12T15:00:00Z",
                "bookmakerOdds": {}
            }
        ]);

        let parsed = events(&payload, "smarkets", "smarkets", true).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "oddspapi:fx-1");
        let outcome = &parsed[0].bookmakers[0].markets[0].outcomes[0];
        assert_eq!(outcome.name, "Arsenal");
        assert_eq!(outcome.price, 2.25);
        assert_eq!(outcome.bet_limit, Some(18.5));
    }

    #[test]
    fn rejects_unreadable_fixture_payloads() {
        assert!(events(&json!({ "unexpected": true }), "coral", "coral", false).is_err());
    }
}
