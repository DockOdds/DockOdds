use chrono::{DateTime, Duration, Timelike, Utc};
use chrono_tz::Europe::London;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{
    books::{Book, Status, identity, valid_feed},
    server::Result,
    settings::{Exchange, Source},
    store,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Outcome {
    pub name: String,
    pub price: f64,
    pub last_update: Option<DateTime<Utc>>,
    pub bet_limit: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Market {
    pub key: String,
    pub last_update: Option<DateTime<Utc>>,
    pub outcomes: Vec<Outcome>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Firm {
    pub key: String,
    pub last_update: Option<DateTime<Utc>>,
    pub markets: Vec<Market>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Event {
    pub id: String,
    pub home_team: String,
    pub away_team: String,
    pub commence_time: DateTime<Utc>,
    #[serde(default)]
    pub bookmakers: Vec<Firm>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Snapshot {
    pub fetched_at: DateTime<Utc>,
    pub events: Vec<Event>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feed {
    pub key: String,
    pub back: String,
    pub lay: &'static str,
    pub remote_back: String,
    pub remote_lay: &'static str,
}

impl Feed {
    pub fn for_book(source: Source, league: &str, book: &Book, exchange: Exchange) -> Option<Self> {
        if book.status == Status::Placeholder {
            return None;
        }
        let lay = exchange.key();
        let back = match book.feed.as_str() {
            "ladbrokes" => "ladbrokes_uk",
            "betfred" => "betfred_uk",
            "888sport" => "sport888",
            "unibet" => "unibet_uk",
            key => key,
        };
        match source {
            Source::TheOddsApi if !back.is_empty() && back != lay && valid_feed(back) => {
                Some(Self {
                    key: format!("{league}/{back}/{lay}"),
                    back: back.into(),
                    lay,
                    remote_back: back.into(),
                    remote_lay: lay,
                })
            }
            Source::Oddspapi if league == "soccer_epl" => {
                let remote_back = papi_book(&book.name)?;
                let remote_lay = if exchange == Exchange::Smarkets {
                    "smarkets"
                } else {
                    "betfair-ex"
                };
                Some(Self {
                    key: format!("oddspapi/{remote_back}/{remote_lay}"),
                    back: back.into(),
                    lay,
                    remote_back,
                    remote_lay,
                })
            }
            _ => None,
        }
    }
}

fn papi_book(name: &str) -> Option<String> {
    let name = identity(name);
    match name.as_str() {
        "coral" | "betfred" | "paddypower" | "williamhill" | "ladbrokes" | "skybet"
        | "virginbet" | "livescorebet" | "bet365" => Some(name),
        "betmgm" => Some("betmgm.co.uk".into()),
        _ => None,
    }
}

pub struct Saved {
    pub snapshot: Snapshot,
    pub hours: i64,
    pub expires_at: DateTime<Utc>,
}

pub fn load(
    db: &Connection,
    source: Source,
    feed: &Feed,
    now: DateTime<Utc>,
) -> Result<Option<Saved>> {
    let latest = store::get::<Snapshot>(db, "odds", &feed.key)?.map(|snapshot| Saved {
        expires_at: snapshot.fetched_at + Duration::hours(6),
        hours: 6,
        snapshot,
    });
    let daily = if source == Source::TheOddsApi {
        store::get::<Snapshot>(db, "daily-odds", &feed.key)?.map(|snapshot| Saved {
            expires_at: daily_expiry(snapshot.fetched_at)
                .min(snapshot.fetched_at + Duration::hours(24)),
            hours: 24,
            snapshot,
        })
    } else {
        None
    };
    Ok(latest
        .into_iter()
        .chain(daily)
        .max_by_key(|saved| (saved.expires_at > now, saved.snapshot.fetched_at)))
}

fn daily_expiry(fetched_at: DateTime<Utc>) -> DateTime<Utc> {
    let local = fetched_at.with_timezone(&London);
    let date = local.date_naive();
    let expiry = if local.hour() < 4 {
        date
    } else {
        date.succ_opt().unwrap_or(date)
    };
    expiry
        .and_hms_opt(4, 0, 0)
        .and_then(|time| time.and_local_timezone(London).single())
        .map(|time| time.with_timezone(&Utc))
        .unwrap_or(fetched_at)
}
