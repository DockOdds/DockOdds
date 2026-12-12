use serde::Serialize;

use crate::{books::identity, settings::Exchange};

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
}
