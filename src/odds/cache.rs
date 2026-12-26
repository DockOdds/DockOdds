//! ============================================================================
//! Module:      crate::odds::cache
//! Purpose:     Cached odds snapshot schema, feed mapping, and expiry windows.
//! Details:     Maps bookmaker/exchange keys per provider, follows `related_to`
//!              similar-price chains, and enforces 6-hour / 04:00 UK cache expiry.
//! ============================================================================

use std::collections::HashSet;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Market {
    pub key: String,
    pub last_update: Option<DateTime<Utc>>,
    pub outcomes: Vec<Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Firm {
    pub key: String,
    pub last_update: Option<DateTime<Utc>>,
    pub markets: Vec<Market>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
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
    /// Resolves a direct provider feed descriptor for `(source, league, book, exchange)`.
    pub fn for_book(source: Source, league: &str, book: &Book, exchange: Exchange) -> Option<Self> {
        if book.status == Status::Placeholder {
            return None;
        }
        let remote_lay = exchange.provider_key(source)?;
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
                    remote_lay,
                })
            }
            Source::Oddspapi if league == "soccer_epl" => {
                let remote_back = papi_book(&book.name)?;
                let back_key = if back.is_empty() {
                    remote_back.clone()
                } else {
                    back.into()
                };
                Some(Self {
                    key: format!("oddspapi/{remote_back}/{remote_lay}"),
                    back: back_key,
                    lay,
                    remote_back,
                    remote_lay,
                })
            }
            Source::PropLine => {
                let remote_back = propline_book(book)?;
                if remote_back == remote_lay {
                    return None;
                }
                Some(Self {
                    key: format!("propline/{league}/{remote_back}/{lay}"),
                    back: remote_back.clone(),
                    lay,
                    remote_back,
                    remote_lay,
                })
            }
            _ => None,
        }
    }

    pub fn resolve(
        db: &Connection,
        source: Source,
        league: &str,
        book_id: &str,
        book: &Book,
        exchange: Exchange,
    ) -> Result<Option<(Self, Option<String>)>> {
        let direct = Self::for_book(source, league, book, exchange);
        if let Some(feed) = &direct {
            let has_link = book
                .related_to
                .as_deref()
                .is_some_and(|parent| !parent.trim().is_empty());
            if !has_link
                || load(db, source, feed, Utc::now())?
                    .is_some_and(|saved| saved.expires_at > Utc::now())
            {
                return Ok(Some((feed.clone(), None)));
            }
        }
        let mut visited = HashSet::from([book_id.to_owned()]);
        let mut next = book.related_to.clone();
        while let Some(parent_id) = next {
            if !visited.insert(parent_id.clone()) {
                break;
            }
            let Some(parent) = store::get::<Book>(db, "book", &parent_id)? else {
                break;
            };
            if parent.status != Status::Blocked
                && let Some(feed) = Self::for_book(source, league, &parent, exchange)
            {
                return Ok(Some((feed, Some(parent.name))));
            }
            next = parent.related_to;
        }
        Ok(direct.map(|feed| (feed, None)))
    }
}

fn papi_book(name: &str) -> Option<String> {
    let name = identity(name);
    match name.as_str() {
        "888sport" | "bet365" | "betano" | "betfred" | "betway" | "boylesports" | "coral"
        | "ladbrokes" | "livescorebet" | "midnite" | "paddypower" | "skybet" | "unibet"
        | "virginbet" | "williamhill" => Some(name),
        "betmgm" => Some("betmgm.co.uk".into()),
        _ => None,
    }
}

/// Maps a workspace bookmaker onto its PropLine bookmaker key, if supported.
fn propline_book(book: &Book) -> Option<String> {
    let feed = book.feed.trim().to_ascii_lowercase();
    let by_feed = match feed.as_str() {
        "bet365" => Some("bet365"),
        "coral" => Some("coral"),
        "ladbrokes" | "ladbrokes_uk" => Some("ladbrokes"),
        "paddypower" => Some("paddypower"),
        "skybet" => Some("skybet"),
        "888sport" | "sport888" => Some("sport888"),
        "unibet" | "unibet_uk" => Some("unibet"),
        "betvictor" => Some("betvictor"),
        "betway" => Some("betway"),
        "betmgm" | "betmgm_uk" => Some("betmgm"),
        "livescorebet" => Some("livescorebet"),
        "pinnacle" => Some("pinnacle"),
        "novibet" => Some("novibet"),
        "starsports" => Some("starsports"),
        "tonybet" => Some("tonybet"),
        "dafabet" => Some("dafabet"),
        "marathon" | "marathonbet" => Some("marathon"),
        "winamax" => Some("winamax"),
        "pmu" => Some("pmu"),
        "draftkings" => Some("draftkings"),
        "fanduel" => Some("fanduel"),
        "caesars" | "williamhill_us" => Some("caesars"),
        "betrivers" => Some("betrivers"),
        "fanatics" => Some("fanatics"),
        "bovada" => Some("bovada"),
        "betonline" | "betonlineag" => Some("betonlineag"),
        "hardrock" | "hardrockbet" => Some("hardrock"),
        "ballybet" => Some("ballybet"),
        "parx" | "betparx" => Some("betparx"),
        "thescorebet" | "thescore_bet" | "espnbet" => Some("thescorebet"),
        "fliff" => Some("fliff"),
        "lowvig" => Some("lowvig"),
        "betus" => Some("betus"),
        "circa" => Some("circa"),
        "bet99" => Some("bet99"),
        "tab_au" => Some("tab_au"),
        "pointsbet_au" => Some("pointsbet_au"),
        "tipico" => Some("tipico"),
        "interwetten" => Some("interwetten"),
        "betclic" => Some("betclic"),
        "codere" => Some("codere"),
        _ => None,
    };
    if let Some(key) = by_feed {
        return Some(key.into());
    }
    let name = identity(&book.name);
    match name.as_str() {
        "bet365" | "coral" | "ladbrokes" | "paddypower" | "skybet" | "unibet" | "betvictor"
        | "betway" | "betmgm" | "livescorebet" | "pinnacle" | "novibet" | "starsports"
        | "tonybet" | "dafabet" | "winamax" | "pmu" | "draftkings" | "fanduel" | "caesars"
        | "betrivers" | "fanatics" | "bovada" | "hardrock" | "ballybet" | "betparx"
        | "thescorebet" | "fliff" | "lowvig" | "betus" | "circa" | "bet99" | "tipico"
        | "interwetten" | "betclic" | "codere" => Some(name),
        "888sport" | "sport888" => Some("sport888".into()),
        "marathonbet" | "marathon" => Some("marathon".into()),
        "betonline" | "betonlineag" => Some("betonlineag".into()),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use chrono::TimeZone;
    use serde_json::json;

    fn sample_book(name: &str, feed: &str, status: &str) -> Book {
        serde_json::from_value(json!({
            "name": name,
            "feed": feed,
            "status": status,
        }))
        .unwrap()
    }

    #[test]
    fn maps_bookmaker_feeds_and_rejects_placeholders_and_exchanges() {
        let ladbrokes = sample_book("Ladbrokes", "ladbrokes", "known");
        let feed = Feed::for_book(Source::TheOddsApi, "soccer_epl", &ladbrokes, Exchange::Smarkets).unwrap();
        assert_eq!(feed.key, "soccer_epl/ladbrokes_uk/smarkets");
        assert_eq!(feed.back, "ladbrokes_uk");

        let placeholder = sample_book("Draft", "coral", "placeholder");
        assert!(Feed::for_book(Source::TheOddsApi, "soccer_epl", &placeholder, Exchange::Smarkets).is_none());

        let same_as_exchange = sample_book("Smarkets", "smarkets", "known");
        assert!(Feed::for_book(Source::TheOddsApi, "soccer_epl", &same_as_exchange, Exchange::Smarkets).is_none());

        let betmgm = sample_book("BetMGM UK", "betmgm", "known");
        let papi = Feed::for_book(Source::Oddspapi, "soccer_epl", &betmgm, Exchange::BetfairExUk).unwrap();
        assert_eq!(papi.key, "oddspapi/betmgm.co.uk/betfair-ex");
        assert!(Feed::for_book(Source::Oddspapi, "soccer_epl", &betmgm, Exchange::Smarkets).is_none());
        assert_eq!(
            Feed::for_book(Source::Oddspapi, "soccer_epl", &betmgm, Exchange::Matchbook)
                .unwrap()
                .key,
            "oddspapi/betmgm.co.uk/matchbook"
        );
        assert!(Feed::for_book(Source::Oddspapi, "soccer_efl_champ", &betmgm, Exchange::BetfairExUk).is_none());

        let propline_lad = Feed::for_book(Source::PropLine, "soccer_epl", &ladbrokes, Exchange::Smarkets).unwrap();
        assert_eq!(propline_lad.key, "propline/soccer_epl/ladbrokes/smarkets");
        assert_eq!(propline_lad.remote_lay, "smarkets");
        let propline_bf = Feed::for_book(Source::PropLine, "soccer_epl", &ladbrokes, Exchange::BetfairExUk).unwrap();
        assert_eq!(propline_bf.key, "propline/soccer_epl/ladbrokes/betfair_ex_uk");
        assert_eq!(propline_bf.remote_lay, "betfair_ex");
    }

    #[test]
    fn calculates_daily_expiry_at_four_am_london_time() {
        let before_four = Utc.with_ymd_and_hms(2026, 12, 11, 2, 30, 0).unwrap();
        assert_eq!(
            daily_expiry(before_four),
            Utc.with_ymd_and_hms(2026, 12, 11, 4, 0, 0).unwrap()
        );

        let after_four = Utc.with_ymd_and_hms(2026, 12, 11, 5, 0, 0).unwrap();
        assert_eq!(
            daily_expiry(after_four),
            Utc.with_ymd_and_hms(2026, 12, 12, 4, 0, 0).unwrap()
        );

        let summer = Utc.with_ymd_and_hms(2026, 7, 10, 10, 0, 0).unwrap();
        assert_eq!(
            daily_expiry(summer),
            Utc.with_ymd_and_hms(2026, 7, 11, 3, 0, 0).unwrap()
        );
    }

    #[test]
    fn load_prefers_unexpired_daily_snapshot_over_expired_latest() {
        let dir = std::env::temp_dir().join(format!("dockodds-cache-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let db = store.open().unwrap();
        let book = sample_book("Coral", "coral", "known");
        let feed = Feed::for_book(Source::TheOddsApi, "soccer_epl", &book, Exchange::Smarkets).unwrap();

        let now = Utc.with_ymd_and_hms(2026, 12, 11, 16, 0, 0).unwrap();
        let expired_latest = Snapshot {
            fetched_at: now - Duration::hours(7),
            events: Vec::new(),
        };
        let valid_daily = Snapshot {
            fetched_at: now - Duration::hours(10),
            events: Vec::new(),
        };
        store::put(&db, "odds", &feed.key, &expired_latest).unwrap();
        store::put(&db, "daily-odds", &feed.key, &valid_daily).unwrap();

        let loaded = load(&db, Source::TheOddsApi, &feed, now).unwrap().unwrap();
        assert_eq!(loaded.hours, 24);
        assert_eq!(loaded.snapshot.fetched_at, valid_daily.fetched_at);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn resolves_feed_through_similar_prices_link_when_direct_feed_missing() {
        let dir = std::env::temp_dir().join(format!("dockodds-cache-map-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let db = store.open().unwrap();

        let coral = sample_book("Coral", "coral", "known");
        let sister: Book = serde_json::from_value(json!({
            "name": "Sister Book",
            "feed": "",
            "status": "known",
            "related_to": "coral",
        }))
        .unwrap();
        store::put(&db, "book", "coral", &coral).unwrap();
        store::put(&db, "book", "sisterbook", &sister).unwrap();

        let (feed, mapped_from) = Feed::resolve(
            &db,
            Source::TheOddsApi,
            "soccer_epl",
            "sisterbook",
            &sister,
            Exchange::Smarkets,
        )
        .unwrap()
        .unwrap();
        assert_eq!(feed.key, "soccer_epl/coral/smarkets");
        assert_eq!(feed.back, "coral");
        assert_eq!(mapped_from.as_deref(), Some("Coral"));

        let _ = std::fs::remove_dir_all(dir);
    }
}
