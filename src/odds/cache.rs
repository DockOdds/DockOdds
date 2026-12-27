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

/// Returns `true` when `league` identifies a multi-runner racing feed
/// (where events carry a race title in `home_team` and an empty `away_team`).
pub(crate) fn is_racing_league(league: &str) -> bool {
    matches!(
        league,
        "horse_racing" | "horse_racing_uk" | "greyhound_racing" | "harness_racing"
    )
}

/// Bookmaker keys served by PropLine's fixed-odds racing (`race_winner`) feed.
const PROPLINE_RACING_BOOKS: &[&str] = &["pointsbet_au", "tab_au"];
/// PropLine exchange key that carries UK, Irish, and international horse racing back + lay quotes.
pub(crate) const PROPLINE_RACING_REFERENCE: &str = "betfair_ex";
/// Display label shown when UK/unlisted bookmakers fall back to PropLine's Betfair Exchange racing feed.
pub(crate) const PROPLINE_RACING_REFERENCE_LABEL: &str = "Betfair Exchange (racing reference)";
/// Maximum number of PropLine bookmaker keys batched into a single `/odds` query.
const MAX_PROPLINE_BATCH_BOOKS: usize = 40;

/// Deduplicated PropLine bookmaker keys and supported lay exchanges for one batched league fetch.
pub(crate) struct PropLineBatchVenues {
    pub back_keys: Vec<String>,
    pub exchanges: Vec<(Exchange, &'static str)>,
}

/// Collects all unique PropLine back bookmaker keys and supported lay exchanges
/// for `league` so one `/odds` call populates every active bookmaker in cache.
pub(crate) fn propline_batch_venues(
    db: &Connection,
    league: &str,
    required_back: &str,
    required_exchange: Exchange,
) -> Result<PropLineBatchVenues> {
    let racing = is_racing_league(league);
    let mut back_keys = Vec::new();
    let mut seen = HashSet::new();
    let mut push_back = |key: String| {
        if back_keys.len() >= MAX_PROPLINE_BATCH_BOOKS || key.is_empty() {
            return;
        }
        if racing
            && key != PROPLINE_RACING_REFERENCE
            && !PROPLINE_RACING_BOOKS.contains(&key.as_str())
        {
            return;
        }
        if seen.insert(key.clone()) {
            back_keys.push(key);
        }
    };
    push_back(required_back.to_owned());
    if racing {
        push_back(PROPLINE_RACING_REFERENCE.to_owned());
    }

    let mut books = store::list::<Book>(db, "book")?;
    books.sort_by(|a, b| a.id.cmp(&b.id));
    for row in books {
        if row.value.status == Status::Blocked || row.value.status == Status::Placeholder {
            continue;
        }
        if let Some(key) = propline_book(&row.value) {
            push_back(key);
        }
    }

    let mut exchanges = Vec::new();
    let candidates: &[Exchange] = if racing {
        &[Exchange::BetfairExUk]
    } else {
        Exchange::ALL
    };
    for &ex in candidates {
        if let Some(remote) = ex.provider_key_for_league(Source::PropLine, league) {
            exchanges.push((ex, remote));
        }
    }
    if !exchanges.iter().any(|(ex, _)| *ex == required_exchange)
        && let Some(remote) = required_exchange.provider_key_for_league(Source::PropLine, league)
    {
        exchanges.push((required_exchange, remote));
    }
    Ok(PropLineBatchVenues {
        back_keys,
        exchanges,
    })
}

impl Feed {
    /// Builds the shared PropLine Betfair Exchange racing reference feed (`price` -> `h2h`, `lay_price` -> `h2h_lay`).
    pub fn propline_racing_reference(league: &str) -> Self {
        let canonical = if league == "horse_racing_uk" {
            "horse_racing"
        } else {
            league
        };
        let lay = Exchange::BetfairExUk.key();
        Self {
            key: format!("propline/{canonical}/{PROPLINE_RACING_REFERENCE}/{lay}"),
            back: PROPLINE_RACING_REFERENCE.into(),
            lay,
            remote_back: PROPLINE_RACING_REFERENCE.into(),
            remote_lay: PROPLINE_RACING_REFERENCE,
        }
    }

    /// Resolves a direct provider feed descriptor for `(source, league, book, exchange)`.
    pub fn for_book(source: Source, league: &str, book: &Book, exchange: Exchange) -> Option<Self> {
        if book.status == Status::Placeholder {
            return None;
        }
        let remote_lay = exchange.provider_key_for_league(source, league)?;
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
                if is_racing_league(league)
                    && !PROPLINE_RACING_BOOKS.contains(&remote_back.as_str())
                {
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
        if let Some(feed) = direct {
            return Ok(Some((feed, None)));
        }
        // PropLine's racing feed serves UK & Irish races via Betfair Exchange (with both back
        // and lay prices) and AU fixed-odds via TAB AU / PointsBet AU. Fall back to the shared
        // Betfair Exchange racing reference feed for UK bookmakers (including correlated pairs
        // like 10bet -> Paddy Power) so horse racing search and refresh work out of the box.
        if source == Source::PropLine
            && is_racing_league(league)
            && exchange == Exchange::BetfairExUk
            && book.status != Status::Placeholder
        {
            return Ok(Some((
                Self::propline_racing_reference(league),
                Some(PROPLINE_RACING_REFERENCE_LABEL.to_owned()),
            )));
        }
        Ok(None)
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

/// Verified PropLine bookmaker keys (excluding lay exchanges `smarkets`, `betfair_ex`, `matchbook`).
const PROPLINE_DIRECT_KEYS: &[&str] = &[
    "admiralbet",
    "admiralbet_de",
    "ballybet",
    "bet105",
    "bet365",
    "bet99",
    "bet9ja",
    "betano_uk",
    "betclic",
    "betclic_pt",
    "betika",
    "betmgm",
    "betonlineag",
    "betparx",
    "betpoint",
    "betrivers",
    "betus",
    "betvictor",
    "betway",
    "betway_za",
    "bovada",
    "caesars",
    "circa",
    "codere",
    "coderemx",
    "coral",
    "courtside",
    "dabble",
    "dafabet",
    "danskespil",
    "dk_predictions",
    "draftkings",
    "efbet",
    "elabet",
    "eplay24",
    "eurobet",
    "fanatics",
    "fanduel",
    "fliff",
    "fortuna_cz",
    "fortuna_pl",
    "genybet",
    "germania",
    "hardrock",
    "heritage",
    "hollywoodbets",
    "interwetten",
    "jazzsports",
    "jouezsport",
    "ladbrokes",
    "ladbrokes_be",
    "livescorebet",
    "lottomatica",
    "lowvig",
    "lvbet",
    "marathon",
    "marcaapuestas",
    "maxbet",
    "meridianbet",
    "merkurbets",
    "merkurxbet",
    "miseojeu",
    "mozzart",
    "napoleon",
    "netbet_ro",
    "norsktipping",
    "novibet",
    "olybet",
    "onexbet",
    "onyx",
    "opap_retail",
    "paddypower",
    "palmerbet",
    "pamestoixima",
    "parlayplay",
    "pick6",
    "pinnacle",
    "placard",
    "playalberta",
    "playup",
    "pmu",
    "pointsbet_au",
    "prizepicks",
    "psk",
    "rebet",
    "sazka",
    "sbobet",
    "sevenbet",
    "skybet",
    "sleeper",
    "snai",
    "soccerbet",
    "solverde",
    "sport888",
    "sportium",
    "sportna",
    "sportpesa",
    "sportsbetting_ag",
    "sportybet_ng",
    "sportzino",
    "starsports",
    "stoiximan",
    "strendus",
    "sts",
    "supabets",
    "superbet_pl",
    "superbet_ro",
    "supersport",
    "synot",
    "tab_au",
    "teapuesto",
    "thescorebet",
    "thrillzz",
    "tipico",
    "tipp3",
    "tippmix",
    "tonybet",
    "totalbet",
    "toto",
    "underdog",
    "unibet",
    "veikkaus",
    "williamhill_it",
    "winamax",
    "winmasters",
    "wplay",
    "youwager",
];

/// Maps a workspace bookmaker onto its PropLine bookmaker key, if supported.
fn propline_book(book: &Book) -> Option<String> {
    let feed = book.feed.trim().to_ascii_lowercase();
    let by_feed = match feed.as_str() {
        "ladbrokes" | "ladbrokes_uk" => Some("ladbrokes"),
        "888sport" | "sport888" => Some("sport888"),
        "unibet" | "unibet_uk" => Some("unibet"),
        "betmgm" | "betmgm_uk" => Some("betmgm"),
        "betano" | "betano_uk" => Some("betano_uk"),
        "marathon" | "marathonbet" => Some("marathon"),
        "caesars" | "williamhill_us" => Some("caesars"),
        "betonline" | "betonlineag" => Some("betonlineag"),
        "hardrock" | "hardrockbet" => Some("hardrock"),
        "parx" | "betparx" => Some("betparx"),
        "thescorebet" | "thescore_bet" | "espnbet" => Some("thescorebet"),
        "tab" | "tab_au" | "tabau" => Some("tab_au"),
        "pointsbet" | "pointsbet_au" | "pointsbetau" => Some("pointsbet_au"),
        key if PROPLINE_DIRECT_KEYS.contains(&key) => Some(key),
        _ => None,
    };
    if let Some(key) = by_feed {
        return Some(key.into());
    }
    let name = identity(&book.name);
    match name.as_str() {
        "888sport" | "sport888" => Some("sport888".into()),
        "betano" => Some("betano_uk".into()),
        "marathonbet" | "marathon" => Some("marathon".into()),
        "betonline" | "betonlineag" => Some("betonlineag".into()),
        "tab" | "tabau" => Some("tab_au".into()),
        "pointsbet" | "pointsbetau" => Some("pointsbet_au".into()),
        key if PROPLINE_DIRECT_KEYS.contains(&key) => Some(key.into()),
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

        // PropLine horse racing only serves TAB AU / PointsBet AU with Betfair Exchange.
        let bet365 = sample_book("bet365", "bet365", "known");
        assert!(Feed::for_book(Source::PropLine, "horse_racing", &bet365, Exchange::Smarkets).is_none());
        assert!(Feed::for_book(Source::PropLine, "horse_racing", &bet365, Exchange::BetfairExUk).is_none());

        let tab_au = sample_book("TAB AU", "", "known");
        assert!(Feed::for_book(Source::PropLine, "horse_racing", &tab_au, Exchange::Smarkets).is_none());
        let racing_feed = Feed::for_book(Source::PropLine, "horse_racing", &tab_au, Exchange::BetfairExUk).unwrap();
        assert_eq!(racing_feed.key, "propline/horse_racing/tab_au/betfair_ex_uk");
        assert_eq!(racing_feed.remote_back, "tab_au");
        assert_eq!(racing_feed.remote_lay, "betfair_ex");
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

    #[test]
    fn resolves_propline_horse_racing_reference_for_uk_correlated_book() {
        let dir = std::env::temp_dir().join(format!("dockodds-cache-hr-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let db = store.open().unwrap();

        let paddy = sample_book("Paddy Power", "paddypower", "known");
        let tenbet: Book = serde_json::from_value(json!({
            "name": "10bet",
            "feed": "10bet",
            "status": "known",
            "related_to": "paddypower",
        }))
        .unwrap();
        store::put(&db, "book", "paddypower", &paddy).unwrap();
        store::put(&db, "book", "10bet", &tenbet).unwrap();

        // Football still resolves via 10bet -> Paddy Power directly on PropLine.
        let (fb_feed, fb_mapped) = Feed::resolve(
            &db,
            Source::PropLine,
            "soccer_epl",
            "10bet",
            &tenbet,
            Exchange::Smarkets,
        )
        .unwrap()
        .unwrap();
        assert_eq!(fb_feed.key, "propline/soccer_epl/paddypower/smarkets");
        assert_eq!(fb_mapped.as_deref(), Some("Paddy Power"));

        // Horse racing with Betfair Exchange resolves to the shared Betfair Exchange reference feed.
        let (hr_feed, hr_mapped) = Feed::resolve(
            &db,
            Source::PropLine,
            "horse_racing",
            "10bet",
            &tenbet,
            Exchange::BetfairExUk,
        )
        .unwrap()
        .unwrap();
        assert_eq!(hr_feed.key, "propline/horse_racing/betfair_ex/betfair_ex_uk");
        assert_eq!(hr_feed.back, "betfair_ex");
        assert_eq!(hr_feed.lay, "betfair_ex_uk");
        assert_eq!(hr_mapped.as_deref(), Some(PROPLINE_RACING_REFERENCE_LABEL));

        // Batch venues for horse racing always include betfair_ex as both back reference and lay exchange.
        let venues = propline_batch_venues(&db, "horse_racing", "betfair_ex", Exchange::BetfairExUk).unwrap();
        assert!(venues.back_keys.contains(&"betfair_ex".to_owned()));
        assert_eq!(venues.exchanges, vec![(Exchange::BetfairExUk, "betfair_ex")]);

        let _ = std::fs::remove_dir_all(dir);
    }
}
