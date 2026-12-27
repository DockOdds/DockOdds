//! ============================================================================
//! Module:      crate::odds::links
//! Purpose:     Safe HTTPS deep-link resolution for bookmakers and exchanges.
//! Details:     Validates provider URLs against strict HTTPS domain allowlists,
//!              blocks Betfair sportsbook/back URLs for lay links, and caches
//!              direct Smarkets event links resolved from Smarkets' public catalog.
//! ============================================================================

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{books::identity, settings::Exchange, store::{self, Store}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Selection,
    Market,
    Event,
    Homepage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BettingLink {
    pub url: String,
    pub kind: LinkKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MatchLinks {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub back: Option<BettingLink>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lay: Option<BettingLink>,
}

const BOOK_DOMAINS: &[(&str, &[&str], &str)] = &[
    ("10bet", &["10bet.co.uk", "10bet.com"], "https://www.10bet.co.uk/sports/"),
    ("888sport", &["888sport.com"], "https://www.888sport.com/"),
    ("sport888", &["888sport.com"], "https://www.888sport.com/"),
    ("bet365", &["bet365.com"], "https://www.bet365.com/"),
    ("betano", &["betano.co.uk"], "https://www.betano.co.uk/"),
    ("betano_uk", &["betano.co.uk"], "https://www.betano.co.uk/"),
    ("betfair", &["betfair.com"], "https://www.betfair.com/sport/"),
    ("betfair_sb_uk", &["betfair.com"], "https://www.betfair.com/sport/"),
    ("betfred", &["betfred.com"], "https://www.betfred.com/"),
    ("betfred_uk", &["betfred.com"], "https://www.betfred.com/"),
    ("betmgm", &["betmgm.co.uk"], "https://www.betmgm.co.uk/"),
    ("betmgm_uk", &["betmgm.co.uk"], "https://www.betmgm.co.uk/"),
    ("betuk", &["betuk.com"], "https://www.betuk.com/"),
    ("betvictor", &["betvictor.com"], "https://www.betvictor.com/"),
    ("betway", &["betway.com"], "https://betway.com/"),
    ("boylesports", &["boylesports.com"], "https://www.boylesports.com/"),
    ("casumo", &["casumo.com"], "https://www.casumo.com/"),
    ("coral", &["coral.co.uk"], "https://sports.coral.co.uk/"),
    ("daznbet", &["daznbet.co.uk", "daznbet.com"], "https://www.daznbet.co.uk/"),
    ("grosvenor", &["grosvenorcasinos.com"], "https://www.grosvenorcasinos.com/sport"),
    ("kwiff", &["kwiff.com"], "https://kwiff.com/"),
    ("ladbrokes", &["ladbrokes.com"], "https://sports.ladbrokes.com/"),
    ("ladbrokes_uk", &["ladbrokes.com"], "https://sports.ladbrokes.com/"),
    ("leovegas", &["leovegas.com"], "https://www.leovegas.co.uk/"),
    ("livescorebet", &["livescorebet.com"], "https://www.livescorebet.com/"),
    ("lottoland", &["lottoland.co.uk"], "https://www.lottoland.co.uk/sportsbook"),
    ("midnite", &["midnite.com"], "https://www.midnite.com/"),
    ("paddypower", &["paddypower.com"], "https://www.paddypower.com/"),
    ("quinnbet", &["quinnbet.com"], "https://www.quinnbet.com/"),
    ("skybet", &["skybet.com"], "https://m.skybet.com/"),
    ("talksportbet", &["talksportbet.com"], "https://www.talksportbet.com/"),
    ("unibet", &["unibet.co.uk"], "https://www.unibet.co.uk/"),
    ("unibet_uk", &["unibet.co.uk"], "https://www.unibet.co.uk/"),
    ("virginbet", &["virginbet.com"], "https://www.virginbet.com/"),
    ("williamhill", &["williamhill.com"], "https://sports.williamhill.com/"),
];

fn book_entry(book_id: &str, book_name: &str, feed_key: &str) -> Option<(&'static [&'static str], &'static str)> {
    let candidates = [
        feed_key.trim().to_ascii_lowercase(),
        book_id.trim().to_ascii_lowercase(),
        identity(book_name),
    ];
    for candidate in &candidates {
        if candidate.is_empty() {
            continue;
        }
        if let Some(&(_, domains, home)) = BOOK_DOMAINS.iter().find(|&&(key, _, _)| key == candidate) {
            return Some((domains, home));
        }
    }
    None
}

fn exchange_entry(exchange: Exchange) -> (&'static [&'static str], &'static str) {
    match exchange {
        Exchange::Smarkets => (&["smarkets.com"], "https://smarkets.com/"),
        Exchange::BetfairExUk => (&["betfair.com"], "https://www.betfair.com/exchange/plus/"),
        Exchange::Matchbook => (&["matchbook.com"], "https://www.matchbook.com/"),
    }
}

/// Validates that `value` is a safe HTTPS URL on `allowed_domains` with no secret query keys.
pub fn safe_url(value: &str, allowed_domains: &[&str]) -> Option<String> {
    if value.is_empty() || value.len() > 2048 || value.bytes().any(|b| b <= b' ') {
        return None;
    }
    let parsed = reqwest::Url::parse(value).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some_and(|port| port != 443)
    {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    let domain_ok = allowed_domains
        .iter()
        .any(|&domain| host == domain || host.ends_with(&format!(".{domain}")));
    if !domain_ok {
        return None;
    }
    for (key, _) in parsed.query_pairs() {
        let lower = key.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "api_key" | "apikey" | "api-key" | "token" | "access_token" | "access-token" | "password" | "session" | "sessionid" | "auth"
        ) {
            return None;
        }
    }
    Some(parsed.into())
}

/// Resolves the best safe HTTPS back-bet link for a bookmaker without borrowing mapped links.
pub fn resolve_back(
    book_id: &str,
    book_name: &str,
    feed_key: &str,
    mapped_book: bool,
    outcome_link: Option<&str>,
    market_link: Option<&str>,
    firm_link: Option<&str>,
) -> Option<BettingLink> {
    let (domains, home) = book_entry(book_id, book_name, if mapped_book { "" } else { feed_key })?;
    if !mapped_book {
        for (raw, kind) in [
            (outcome_link, LinkKind::Selection),
            (market_link, LinkKind::Market),
            (firm_link, LinkKind::Event),
        ] {
            if let Some(url) = raw.and_then(|value| safe_url(value, domains)) {
                return Some(BettingLink { url, kind });
            }
        }
    }
    Some(BettingLink {
        url: home.into(),
        kind: LinkKind::Homepage,
    })
}

/// Resolves the best safe HTTPS lay-bet link for an exchange, blocking back-only URLs.
pub fn resolve_lay(
    exchange: Exchange,
    mapped_exchange: bool,
    outcome_link: Option<&str>,
    market_link: Option<&str>,
    firm_link: Option<&str>,
) -> BettingLink {
    let (domains, home) = exchange_entry(exchange);
    if !mapped_exchange {
        for (raw, kind) in [
            (outcome_link, LinkKind::Selection),
            (market_link, LinkKind::Market),
            (firm_link, LinkKind::Event),
        ] {
            if let Some(url) = raw.and_then(|value| safe_url(value, domains)) {
                if exchange == Exchange::BetfairExUk && !is_safe_betfair_exchange_url(&url) {
                    continue;
                }
                return BettingLink { url, kind };
            }
        }
    }
    BettingLink {
        url: home.into(),
        kind: LinkKind::Homepage,
    }
}

fn is_safe_betfair_exchange_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if !parsed.path().starts_with("/exchange/") {
        return false;
    }
    !parsed.query_pairs().any(|(key, value)| {
        matches!(
            key.to_ascii_lowercase().as_str(),
            "side" | "betside" | "bettype"
        ) && value.eq_ignore_ascii_case("back")
    })
}

#[derive(Deserialize, Serialize)]
struct CachedSmarketsLink {
    url: String,
    expires_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct SmarketsEventsResponse {
    #[serde(default)]
    events: Vec<SmarketsEvent>,
}

#[derive(Deserialize)]
struct SmarketsEvent {
    id: String,
    name: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    full_slug: String,
    start_datetime: Option<DateTime<Utc>>,
}

/// Resolves and caches a direct Smarkets event page URL via Smarkets' free public catalog API.
pub async fn enrich_smarkets_link(
    client: &reqwest::Client,
    store: &Store,
    event_id: &str,
    event_name: &str,
    league: &str,
    starts_at: DateTime<Utc>,
) -> Option<BettingLink> {
    let now = Utc::now();
    if let Ok(db) = store.open()
        && let Ok(Some(cached)) = store::get::<CachedSmarketsLink>(&db, "smarkets_link", event_id)
        && cached.expires_at > now
        && let Some(url) = safe_url(&cached.url, &["smarkets.com"])
    {
        return Some(BettingLink {
            url,
            kind: LinkKind::Event,
        });
    }

    if cfg!(test) {
        return None;
    }

    let min = (starts_at - chrono::Duration::minutes(30))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let max = (starts_at + chrono::Duration::minutes(30))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let mut query: Vec<(&str, String)> = vec![
        ("state", "upcoming".into()),
        ("state", "live".into()),
        ("start_datetime_min", min),
        ("start_datetime_max", max),
        ("limit", "100".into()),
    ];
    if league.starts_with("soccer_") {
        query.push(("type", "football_match".into()));
    }

    let response = client
        .get("https://api.smarkets.com/v3/events/")
        .query(&query)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: SmarketsEventsResponse = response.json().await.ok()?;
    let url = match_smarkets_event(event_name, starts_at, &payload.events)?;
    let safe = safe_url(&url, &["smarkets.com"])?;
    if let Ok(db) = store.open() {
        let _ = store::put(
            &db,
            "smarkets_link",
            event_id,
            &CachedSmarketsLink {
                url: safe.clone(),
                expires_at: starts_at + chrono::Duration::hours(6),
            },
        );
    }
    Some(BettingLink {
        url: safe,
        kind: LinkKind::Event,
    })
}

fn match_smarkets_event(
    event_name: &str,
    starts_at: DateTime<Utc>,
    candidates: &[SmarketsEvent],
) -> Option<String> {
    let (home, away) = split_matchup(event_name)?;
    let home_tokens = team_tokens(home);
    let away_tokens = team_tokens(away);
    if home_tokens.is_empty() || away_tokens.is_empty() {
        return None;
    }

    let mut best: Option<(i32, &SmarketsEvent)> = None;
    for candidate in candidates {
        if !candidate.id.chars().all(|ch| ch.is_ascii_digit())
            || candidate.id.is_empty()
            || !candidate.full_slug.starts_with('/')
        {
            continue;
        }
        let slug_text = candidate.slug.replace('-', " ");
        let haystack_name = split_matchup(&candidate.name);
        let haystack_slug = split_matchup(&slug_text);
        let score = [haystack_name, haystack_slug]
            .into_iter()
            .flatten()
            .map(|(ch, ca)| {
                let h = team_score(&home_tokens, &team_tokens(ch));
                let a = team_score(&away_tokens, &team_tokens(ca));
                if h > 0 && a > 0 { h + a } else { 0 }
            })
            .max()
            .unwrap_or(0);
        if score == 0 {
            continue;
        }
        let time_bonus = candidate
            .start_datetime
            .map(|at| {
                let diff = (at - starts_at).num_minutes().abs();
                if diff <= 5 { 20 } else if diff <= 30 { 10 } else { 0 }
            })
            .unwrap_or(0);
        let total = score + time_bonus;
        if best.is_none_or(|(prev, _)| total > prev) {
            best = Some((total, candidate));
        }
    }

    let (_, matched) = best?;
    let slug = matched.full_slug.trim_end_matches('/');
    Some(format!("https://smarkets.com/event/{}{slug}/", matched.id))
}

fn split_matchup(raw: &str) -> Option<(&str, &str)> {
    for sep in [" vs. ", " vs ", " v ", " - "] {
        if let Some((a, b)) = raw.split_once(sep) {
            return Some((a.trim(), b.trim()));
        }
    }
    None
}

fn team_tokens(raw: &str) -> Vec<String> {
    let folded: String = raw
        .chars()
        .map(|ch| match ch {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' | 'Ø' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ñ' | 'Ñ' => 'n',
            'ç' | 'Ç' => 'c',
            ch if ch.is_ascii_alphanumeric() => ch.to_ascii_lowercase(),
            _ => ' ',
        })
        .collect();
    let mut tokens: Vec<String> = folded
        .split_whitespace()
        .filter(|tok| {
            !matches!(
                *tok,
                "fc" | "afc" | "cf" | "sc" | "fsv" | "sv" | "ac" | "rc" | "cd" | "ud"
                    | "de" | "la" | "el" | "the" | "1" | "04" | "05" | "1899"
            )
        })
        .map(str::to_owned)
        .collect();
    if tokens.is_empty() {
        tokens = folded.split_whitespace().map(str::to_owned).collect();
    }
    tokens
}

fn team_score(target: &[String], candidate: &[String]) -> i32 {
    if target.is_empty() || candidate.is_empty() {
        return 0;
    }
    let mut hits = 0;
    for a in target {
        if candidate
            .iter()
            .any(|b| a == b || (a.len() >= 3 && b.len() >= 3 && (a.starts_with(b) || b.starts_with(a))))
        {
            hits += 1;
        }
    }
    if hits == 0 {
        return 0;
    }
    let exact_bonus = i32::from(target == candidate) * 20;
    hits * 25 + exact_bonus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_allowed_https_domains_and_blocks_unsafe_links() {
        assert!(safe_url("https://sports.coral.co.uk/event/123", &["coral.co.uk"]).is_some());
        assert!(safe_url("http://sports.coral.co.uk/event/123", &["coral.co.uk"]).is_none());
        assert!(safe_url("https://evil.example/coral.co.uk", &["coral.co.uk"]).is_none());
        assert!(safe_url("https://sports.coral.co.uk/?token=abc", &["coral.co.uk"]).is_none());
    }

    #[test]
    fn resolves_deep_link_then_homepage_and_never_borrows_mapped_book_links() {
        let deep = resolve_back(
            "coral",
            "Coral",
            "coral",
            false,
            Some("https://sports.coral.co.uk/event/42"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(deep.kind, LinkKind::Selection);
        assert_eq!(deep.url, "https://sports.coral.co.uk/event/42");

        let mapped = resolve_back(
            "midnite",
            "Midnite",
            "coral",
            true,
            Some("https://sports.coral.co.uk/event/42"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(mapped.kind, LinkKind::Homepage);
        assert_eq!(mapped.url, "https://www.midnite.com/");
    }

    #[test]
    fn resolves_lay_links_and_blocks_betfair_sportsbook_or_back_urls() {
        let bad_bf = resolve_lay(
            Exchange::BetfairExUk,
            false,
            Some("https://www.betfair.com/sport/football/event/1"),
            Some("https://www.betfair.com/exchange/plus/football/market/1.234?side=back"),
            Some("https://www.betfair.com/exchange/plus/football/market/1.234"),
        );
        assert_eq!(bad_bf.kind, LinkKind::Event);
        assert_eq!(bad_bf.url, "https://www.betfair.com/exchange/plus/football/market/1.234");

        let mapped_smarkets = resolve_lay(
            Exchange::Smarkets,
            true,
            Some("https://www.betfair.com/exchange/plus/football/market/1.234"),
            None,
            None,
        );
        assert_eq!(mapped_smarkets.kind, LinkKind::Homepage);
        assert_eq!(mapped_smarkets.url, "https://smarkets.com/");
    }

    #[test]
    fn matches_smarkets_events_across_accents_prefixes_and_short_names() {
        use chrono::TimeZone;

        let kickoff = Utc.with_ymd_and_hms(2026, 12, 13, 14, 0, 0).unwrap();
        let events = vec![
            SmarketsEvent {
                id: "45472910".into(),
                name: "Arsenal vs Bournemouth".into(),
                slug: "arsenal-vs-afc-bournemouth".into(),
                full_slug: "/sport/football/england-premier-league/2026/12/13/14-00/arsenal-vs-afc-bournemouth".into(),
                start_datetime: Some(kickoff),
            },
            SmarketsEvent {
                id: "45473152".into(),
                name: "Mainz vs SC Freiburg".into(),
                slug: "1-fsv-mainz-05-vs-sc-freiburg".into(),
                full_slug: "/sport/football/germany-bundesliga/2026/12/13/14-30/1-fsv-mainz-05-vs-sc-freiburg".into(),
                start_datetime: Some(kickoff + chrono::Duration::minutes(30)),
            },
            SmarketsEvent {
                id: "45472780".into(),
                name: "Atlético Madrid vs Valencia".into(),
                slug: "atletico-de-madrid-vs-valencia".into(),
                full_slug: "/sport/football/spain-la-liga/2026/12/13/13-00/atletico-de-madrid-vs-valencia".into(),
                start_datetime: Some(kickoff - chrono::Duration::hours(1)),
            },
        ];

        assert_eq!(
            match_smarkets_event("Arsenal v Bournemouth", kickoff, &events).as_deref(),
            Some("https://smarkets.com/event/45472910/sport/football/england-premier-league/2026/12/13/14-00/arsenal-vs-afc-bournemouth/")
        );
        assert_eq!(
            match_smarkets_event("FSV Mainz 05 v SC Freiburg", kickoff + chrono::Duration::minutes(30), &events).as_deref(),
            Some("https://smarkets.com/event/45473152/sport/football/germany-bundesliga/2026/12/13/14-30/1-fsv-mainz-05-vs-sc-freiburg/")
        );
        assert_eq!(
            match_smarkets_event("Atletico Madrid v Valencia", kickoff - chrono::Duration::hours(1), &events).as_deref(),
            Some("https://smarkets.com/event/45472780/sport/football/spain-la-liga/2026/12/13/13-00/atletico-de-madrid-vs-valencia/")
        );
        assert!(match_smarkets_event("Chelsea v Liverpool", kickoff, &events).is_none());
    }
}
