use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{
    odds::cache::{Event, Firm, Market, Outcome},
    server::{Error, Result},
};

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
            markets: vec![Market {
                key: if lay { "h2h_lay" } else { "h2h" }.into(),
                last_update: None,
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
