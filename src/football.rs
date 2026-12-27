//! ============================================================================
//! Module:      crate::football
//! Purpose:     Configurable sports catalog and provider league key registry.
//! Details:     Defines the default sports list (Football and Horse Racing
//!              enabled first alongside other sports), validates custom edits,
//!              and resolves sport/league lookups for matching and to-dos.
//! ============================================================================

use std::collections::HashSet;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{
    server::{Error, Result},
    settings::Source,
    store,
};

pub const LEAGUES: &[(&str, &str)] = &[
    ("soccer_epl", "Premier League"),
    ("soccer_efl_champ", "Championship"),
    ("soccer_england_league1", "League One"),
    ("soccer_england_league2", "League Two"),
    ("soccer_uefa_champs_league", "Champions League"),
    ("soccer_uefa_europa_league", "Europa League"),
    ("soccer_uefa_europa_conference_league", "Conference League"),
    ("soccer_spain_la_liga", "La Liga"),
    ("soccer_germany_bundesliga", "Bundesliga"),
];

/// Static `(league_key, display_name)` descriptor used for default sport tables.
type DefaultLeague = (&'static str, &'static str);
/// Static `(sport_id, display_name, enabled, leagues)` descriptor for default sports.
type DefaultSport = (&'static str, &'static str, bool, &'static [DefaultLeague]);

const DEFAULT_SPORTS: &[DefaultSport] = &[
    ("football", "Football", true, LEAGUES),
    (
        "horse_racing",
        "Horse Racing",
        true,
        &[("horse_racing_uk", "UK & Irish Racing")],
    ),
    (
        "basketball",
        "Basketball",
        true,
        &[
            ("basketball_nba", "NBA"),
            ("basketball_euroleague", "EuroLeague"),
        ],
    ),
    (
        "american_football",
        "American Football",
        true,
        &[("americanfootball_nfl", "NFL")],
    ),
    (
        "rugby_union",
        "Rugby Union",
        true,
        &[("rugbyunion_six_nations", "Six Nations")],
    ),
    (
        "rugby_league",
        "Rugby League",
        true,
        &[("rugbyleague_nrl", "NRL")],
    ),
    (
        "cricket",
        "Cricket",
        true,
        &[
            ("cricket_international_t20", "International T20"),
            ("cricket_odi", "ODI"),
            ("cricket_test_match", "Test Matches"),
        ],
    ),
    (
        "mma",
        "MMA",
        true,
        &[("mma_mixed_martial_arts", "MMA / UFC")],
    ),
    ("boxing", "Boxing", true, &[("boxing_boxing", "Boxing")]),
    (
        "ice_hockey",
        "Ice Hockey",
        true,
        &[("icehockey_nhl", "NHL")],
    ),
    ("baseball", "Baseball", false, &[("baseball_mlb", "MLB")]),
    (
        "tennis",
        "Tennis",
        false,
        &[
            ("tennis_atp_wimbledon", "ATP Wimbledon"),
            ("tennis_wta_wimbledon", "WTA Wimbledon"),
        ],
    ),
    (
        "golf",
        "Golf",
        false,
        &[("golf_masters_tournament_winner", "Masters")],
    ),
];

/// Verified OddsPapi v4 sports catalog (Premier League tournament 17).
const ODDSPAPI_SPORTS: &[DefaultSport] = &[(
    "football",
    "Football",
    true,
    &[("soccer_epl", "Premier League")],
)];

/// Verified PropLine v1 canonical sports and leagues catalog.
const PROPLINE_SPORTS: &[DefaultSport] = &[
    (
        "football",
        "Football",
        true,
        &[
            ("soccer_epl", "Premier League"),
            ("soccer_championship", "Championship"),
            ("soccer_england_league2", "League Two"),
            ("soccer_scottish_premiership", "Scottish Premiership"),
            ("soccer_uefa_champions_league", "Champions League"),
            ("soccer_uefa_europa_league", "Europa League"),
            ("soccer_la_liga", "La Liga"),
            ("soccer_serie_a", "Serie A"),
            ("soccer_ligue_1", "Ligue 1"),
            ("soccer_primeira_liga", "Primeira Liga"),
            ("soccer_belgium_pro_league", "Belgian Pro League"),
            ("soccer_a_league", "A-League"),
        ],
    ),
    (
        "horse_racing",
        "Horse Racing",
        true,
        &[("horse_racing", "Horse Racing")],
    ),
    (
        "basketball",
        "Basketball",
        true,
        &[
            ("basketball_nba", "NBA"),
            ("basketball_euroleague", "EuroLeague"),
            ("basketball_ncaab", "NCAAB"),
        ],
    ),
    (
        "american_football",
        "American Football",
        true,
        &[
            ("football_nfl", "NFL"),
            ("football_ncaaf", "NCAAF"),
        ],
    ),
    ("ice_hockey", "Ice Hockey", true, &[("hockey_nhl", "NHL")]),
    ("mma", "MMA", true, &[("mma_ufc", "MMA / UFC")]),
    ("boxing", "Boxing", true, &[("boxing", "Boxing")]),
    (
        "rugby_union",
        "Rugby Union",
        true,
        &[("rugby_union", "Rugby Union")],
    ),
    ("cricket", "Cricket", true, &[("cricket", "Cricket")]),
    ("darts", "Darts", true, &[("darts", "Darts")]),
    ("tennis", "Tennis", true, &[("tennis", "Tennis")]),
    ("baseball", "Baseball", false, &[("baseball_mlb", "MLB")]),
    ("golf", "Golf", false, &[("golf", "Golf")]),
];

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct League {
    pub key: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Sport {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub leagues: Vec<League>,
}

/// Builds a `Vec<Sport>` from a static default sports table.
fn build_defaults(table: &[DefaultSport]) -> Vec<Sport> {
    table
        .iter()
        .map(|&(id, name, enabled, leagues)| Sport {
            id: id.into(),
            name: name.into(),
            enabled,
            leagues: leagues
                .iter()
                .map(|&(key, label)| League {
                    key: key.into(),
                    name: label.into(),
                })
                .collect(),
        })
        .collect()
}

/// Builds the default sports and leagues catalog for The Odds API / manual entry.
#[cfg(test)]
pub fn defaults() -> Vec<Sport> {
    defaults_for(Source::TheOddsApi)
}

/// Builds the default sports and leagues catalog tailored to `source`.
pub fn defaults_for(source: Source) -> Vec<Sport> {
    match source {
        Source::TheOddsApi | Source::Manual => build_defaults(DEFAULT_SPORTS),
        Source::Oddspapi => build_defaults(ODDSPAPI_SPORTS),
        Source::PropLine => build_defaults(PROPLINE_SPORTS),
    }
}

fn store_key(source: Source) -> &'static str {
    match source {
        Source::TheOddsApi | Source::Manual => "sports",
        Source::Oddspapi => "sports:oddspapi",
        Source::PropLine => "sports:propline",
    }
}

/// Checks that a sport or league key is 1–64 ASCII alphanumeric/`_`/`-` characters.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// Converts a display sport name into a lowercase underscore-separated identifier.
pub fn sport_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_sep = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !slug.is_empty() && !prev_sep {
            slug.push('_');
            prev_sep = true;
        }
    }
    slug.trim_end_matches('_').to_owned()
}

/// Looks up a default league display label by key across all provider tables (used by tests).
#[cfg(test)]
pub fn league_name(key: &str) -> Option<&'static str> {
    [DEFAULT_SPORTS, PROPLINE_SPORTS, ODDSPAPI_SPORTS]
        .into_iter()
        .flatten()
        .flat_map(|(_, _, _, leagues)| leagues.iter())
        .find_map(|&(id, label)| (id == key).then_some(label))
}

/// Loads the configured sports list for `source` from SQLite, falling back to `defaults_for(source)`.
pub fn list_for(db: &Connection, source: Source) -> Result<Vec<Sport>> {
    match store::get::<Vec<Sport>>(db, "settings", store_key(source))? {
        Some(sports) if !sports.is_empty() => Ok(sports),
        _ => Ok(defaults_for(source)),
    }
}

/// Validates and normalises a user-submitted sports catalog, rejecting duplicates or all-disabled lists.
pub fn validate_and_clean(input: Vec<Sport>) -> Result<Vec<Sport>> {
    if input.is_empty() || input.len() > 50 {
        return Err(Error::bad("Keep between 1 and 50 configured sports."));
    }
    let mut seen_sports = HashSet::new();
    let mut seen_leagues = HashSet::new();
    let mut cleaned = Vec::with_capacity(input.len());

    for sport in input {
        let name = sport.name.trim();
        if name.is_empty() || name.len() > 80 {
            return Err(Error::bad("Each sport must have a name up to 80 characters."));
        }
        let id = if sport.id.trim().is_empty() {
            sport_slug(name)
        } else {
            sport.id.trim().to_ascii_lowercase()
        };
        if !valid_key(&id) || !seen_sports.insert(id.clone()) {
            return Err(Error::bad("Each sport must have a unique valid identifier."));
        }
        if sport.leagues.is_empty() || sport.leagues.len() > 50 {
            return Err(Error::bad(
                "Each sport must have between 1 and 50 league keys.",
            ));
        }
        let mut leagues = Vec::with_capacity(sport.leagues.len());
        for league in sport.leagues {
            let key = league.key.trim().to_ascii_lowercase();
            let label = league.name.trim();
            if !valid_key(&key) || label.is_empty() || label.len() > 100 {
                return Err(Error::bad(
                    "Each league needs a valid provider key and a label up to 100 characters.",
                ));
            }
            if !seen_leagues.insert(key.clone()) {
                return Err(Error::bad("League keys must be unique across sports."));
            }
            leagues.push(League {
                key,
                name: label.into(),
            });
        }
        cleaned.push(Sport {
            id,
            name: name.into(),
            enabled: sport.enabled,
            leagues,
        });
    }

    if !cleaned.iter().any(|sport| sport.enabled) {
        return Err(Error::bad("Enable at least one sport."));
    }
    Ok(cleaned)
}

/// Validates and persists the default sports catalog in SQLite.
#[cfg(test)]
pub fn save(db: &Connection, input: Vec<Sport>) -> Result<Vec<Sport>> {
    save_for(db, Source::TheOddsApi, input)
}

/// Validates and persists the configured sports catalog for `source` in SQLite.
pub fn save_for(db: &Connection, source: Source, input: Vec<Sport>) -> Result<Vec<Sport>> {
    let cleaned = validate_and_clean(input)?;
    store::put(db, "settings", store_key(source), &cleaned)?;
    Ok(cleaned)
}

/// Returns `(league_key, league_name)` pairs across all currently enabled sports for `source`.
pub fn enabled_leagues_for(db: &Connection, source: Source) -> Result<Vec<(String, String)>> {
    Ok(list_for(db, source)?
        .into_iter()
        .filter(|sport| sport.enabled)
        .flat_map(|sport| {
            sport
                .leagues
                .into_iter()
                .map(|league| (league.key, league.name))
        })
        .collect())
}

/// Looks up a configured sport by its identifier for `source`.
pub fn find_sport_for(db: &Connection, source: Source, id: &str) -> Result<Option<Sport>> {
    Ok(list_for(db, source)?.into_iter().find(|sport| sport.id == id))
}

/// Looks up a configured sport by its identifier in the default catalog.
#[cfg(test)]
pub fn find_sport(db: &Connection, id: &str) -> Result<Option<Sport>> {
    find_sport_for(db, Source::TheOddsApi, id)
}

/// Looks up the owning sport and league entry for a given league key, preferring `source`'s catalog
/// and falling back across other provider catalogs so saved tasks remain valid after switching APIs.
pub fn find_league_for(
    db: &Connection,
    source: Source,
    key: &str,
) -> Result<Option<(Sport, League)>> {
    for sport in list_for(db, source)? {
        if let Some(league) = sport.leagues.iter().find(|league| league.key == key).cloned() {
            return Ok(Some((sport, league)));
        }
    }
    for other in [Source::TheOddsApi, Source::PropLine, Source::Oddspapi] {
        if other == source {
            continue;
        }
        for sport in list_for(db, other)? {
            if let Some(league) = sport.leagues.iter().find(|league| league.key == key).cloned() {
                return Ok(Some((sport, league)));
            }
        }
    }
    Ok(None)
}

/// Looks up the owning sport and league entry across configured provider catalogs.
pub fn find_league(db: &Connection, key: &str) -> Result<Option<(Sport, League)>> {
    find_league_for(db, Source::TheOddsApi, key)
}

/// Resolves the default sport for `source` (preferring enabled Football, then first enabled sport).
pub fn default_sport_for(db: &Connection, source: Source) -> Result<Sport> {
    let sports = list_for(db, source)?;
    sports
        .iter()
        .find(|sport| sport.id == "football" && sport.enabled)
        .or_else(|| sports.iter().find(|sport| sport.enabled))
        .cloned()
        .ok_or_else(|| Error::bad("Enable at least one sport in Settings."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn defaults_include_football_enabled_and_validate_cleanly() {
        let catalog = defaults();
        assert_eq!(catalog[0].id, "football");
        assert!(catalog[0].enabled);
        assert_eq!(catalog[0].leagues.len(), LEAGUES.len());
        assert_eq!(catalog[1].id, "horse_racing");
        assert!(catalog[1].enabled);
        assert!(validate_and_clean(catalog).is_ok());
    }

    #[test]
    fn saves_custom_sports_and_rejects_all_disabled_or_duplicate_keys() {
        let dir = std::env::temp_dir().join(format!("dockodds-sports-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let db = store.open().unwrap();

        let all_disabled = vec![Sport {
            id: "darts".into(),
            name: "Darts".into(),
            enabled: false,
            leagues: vec![League {
                key: "darts_pdc".into(),
                name: "PDC".into(),
            }],
        }];
        assert!(save(&db, all_disabled).is_err());

        let mut custom = defaults();
        custom.push(Sport {
            id: String::new(),
            name: "Darts".into(),
            enabled: true,
            leagues: vec![League {
                key: "darts_pdc".into(),
                name: "PDC".into(),
            }],
        });
        let saved = save(&db, custom).unwrap();
        assert!(saved.iter().any(|s| s.id == "darts"));
        assert!(find_league(&db, "darts_pdc").unwrap().is_some());
        assert!(find_sport(&db, "darts").unwrap().is_some());

        let _ = std::fs::remove_dir_all(dir);
    }
}
