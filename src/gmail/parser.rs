//! ============================================================================
//! Module:      crate::gmail::parser
//! Purpose:     Email reload-offer filtering, classification, and extraction.
//! Details:     Filters inbox emails in Rust for bookmaker reload offers
//!              (singles and accumulators only; rejecting bet builders and
//!              non-sports casino noise), extracts qualifying conditions (stake,
//!              count, single/acca legs, min leg/combined odds) and reward
//!              details (free-bet count, stake, format, odds), and assigns a
//!              deterministic relevance score.
//! ============================================================================

use serde::{Deserialize, Serialize};

use crate::{
    books::Book,
    store::Row,
    tasks::{AccaRules, Format},
};

/// Maximum characters scanned from a single email body to bound CPU work.
const MAX_SCAN_CHARS: usize = 32_768;

/// Filter preferences controlling which emails are accepted as reload offers.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct FilterRules {
    pub allow_singles: bool,
    pub allow_accas: bool,
    pub exclude_bet_builders: bool,
    pub exclude_non_sports: bool,
}

impl Default for FilterRules {
    fn default() -> Self {
        Self {
            allow_singles: true,
            allow_accas: true,
            exclude_bet_builders: true,
            exclude_non_sports: true,
        }
    }
}

/// Outcome of classifying a single inbox email against reload-offer rules.
#[derive(Clone, Debug, PartialEq)]
pub enum FilterOutcome {
    Matched(Box<ParsedOffer>),
    RejectedBetBuilder,
    RejectedNonSports,
    RejectedFormat,
    NoMatch,
}

/// Structured qualifying conditions and reward details extracted from a reload email.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ParsedOffer {
    pub matched_keywords: Vec<String>,
    pub detected_book: Option<String>,
    pub detected_book_name: Option<String>,
    pub qualifying_count: u8,
    pub qualifying_stake: Option<f64>,
    pub qualifying_format: Format,
    pub qualifying_acca: Option<AccaRules>,
    pub min_odds: Option<f64>,
    pub free_count: u8,
    pub free_stake: Option<f64>,
    pub reward_format: Format,
    pub reward_acca: Option<AccaRules>,
    pub reward_min_odds: Option<f64>,
    pub free_stake_returned: bool,
    pub score: u8,
}

/// Strips HTML tags, style/script blocks, and decodes common HTML entities.
pub fn strip_html(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len().min(MAX_SCAN_CHARS));
    let mut i = 0usize;
    let mut in_tag = false;
    while i < bytes.len() && out.len() < MAX_SCAN_CHARS {
        if !in_tag && bytes[i] == b'<' {
            if lower[i..].starts_with("<style") {
                if let Some(end) = lower[i..].find("</style>") {
                    i += end + 8;
                    continue;
                }
            } else if lower[i..].starts_with("<script")
                && let Some(end) = lower[i..].find("</script>")
            {
                i += end + 9;
                continue;
            }
            in_tag = true;
            out.push(' ');
            i += 1;
            continue;
        }
        if in_tag {
            if bytes[i] == b'>' {
                in_tag = false;
            }
            i += 1;
            continue;
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&pound;", "£")
        .replace("&#163;", "£")
        .replace("&euro;", "€")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

/// Collapses consecutive whitespace into single spaces, bounded to `max_chars`.
pub fn collapse_whitespace(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_chars));
    let mut prev_space = true;
    for ch in input.chars() {
        if out.len() >= max_chars {
            break;
        }
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_owned()
}

/// Classifies an email against keywords, format rules (singles/accas only, no bet builders),
/// and bookmakers, returning structured qualifying + reward fields when matched.
pub fn classify_email(
    from: &str,
    subject: &str,
    body: &str,
    keywords: &[String],
    books: &[Row<Book>],
    rules: &FilterRules,
) -> FilterOutcome {
    let combined = format!("{subject}\n{body}");
    let combined_lower = combined.to_ascii_lowercase();
    let normalised = combined_lower.replace(['-', '–', '—'], " ");

    let mut matched = Vec::new();
    for kw in keywords {
        let needle = kw.trim().to_ascii_lowercase();
        if needle.is_empty() {
            continue;
        }
        if contains_phrase(&combined_lower, &needle)
            && !matched.iter().any(|m: &String| m.eq_ignore_ascii_case(kw))
        {
            matched.push(kw.trim().to_owned());
        }
    }
    if matched.is_empty() {
        return FilterOutcome::NoMatch;
    }

    if rules.exclude_bet_builders && is_bet_builder(&normalised) {
        return FilterOutcome::RejectedBetBuilder;
    }
    if rules.exclude_non_sports && is_non_sports_promo(&normalised) {
        return FilterOutcome::RejectedNonSports;
    }

    let sender_and_text = format!("{} {}", from.to_ascii_lowercase(), combined_lower);
    let (detected_book, detected_book_name) = detect_bookmaker(&sender_and_text, books);

    let (qualifying_count, qualifying_stake, free_count, free_stake) =
        extract_counts_and_stakes(&combined_lower);
    let min_odds = extract_min_odds(&combined_lower);
    let min_leg = extract_min_leg_odds(&combined_lower);
    let combined_odds = extract_combined_odds(&combined_lower).or(min_odds);

    let (qualifying_format, qualifying_acca) =
        detect_qualifying_format(&normalised, min_leg, combined_odds);
    match qualifying_format {
        Format::Single if !rules.allow_singles => return FilterOutcome::RejectedFormat,
        Format::Accumulator if !rules.allow_accas => return FilterOutcome::RejectedFormat,
        _ => {}
    }

    let (reward_format, reward_acca) =
        detect_reward_format(&normalised, min_leg, combined_odds);
    let free_stake_returned = contains_phrase(&normalised, "stake returned")
        || contains_phrase(&normalised, "stake included");
    let reward_min_odds = extract_reward_min_odds(&combined_lower);

    let score = compute_score(
        detected_book.is_some(),
        detected_book_name.is_some(),
        matched.len(),
        qualifying_stake.is_some(),
        free_stake.is_some(),
        min_odds.is_some() || qualifying_acca.is_some(),
    );

    FilterOutcome::Matched(Box::new(ParsedOffer {
        matched_keywords: matched,
        detected_book,
        detected_book_name,
        qualifying_count,
        qualifying_stake,
        qualifying_format,
        qualifying_acca,
        min_odds,
        free_count,
        free_stake,
        reward_format,
        reward_acca,
        reward_min_odds,
        free_stake_returned,
        score,
    }))
}

fn is_bet_builder(normalised: &str) -> bool {
    const BET_BUILDER_TERMS: &[&str] = &[
        "bet builder",
        "betbuilder",
        "same game multi",
        "same game parlay",
        "build a bet",
        "buildabet",
        "pickyourpunt",
        "pick your punt",
        "requestabet",
        "request a bet",
        "create a bet",
        "#yourodds",
        "your odds",
        "bet maker",
    ];
    BET_BUILDER_TERMS
        .iter()
        .any(|term| contains_phrase(normalised, term) || normalised.contains(term))
}

fn is_non_sports_promo(normalised: &str) -> bool {
    const CASINO_AND_EXOTIC_TERMS: &[&str] = &[
        "free spins",
        "bonus spins",
        "casino bonus",
        "live casino",
        "blackjack",
        "roulette",
        "slot games",
        "slots bonus",
        "bingo bonus",
        "poker bonus",
        "scratchcard",
        "each way",
        "lucky 15",
        "lucky 31",
        "lucky 63",
        "super heinz",
        "trixie",
        "yankee",
    ];
    if CASINO_AND_EXOTIC_TERMS
        .iter()
        .any(|term| contains_phrase(normalised, term))
    {
        return true;
    }
    let mentions_racing = contains_phrase(normalised, "horse racing")
        || contains_phrase(normalised, "greyhounds")
        || contains_phrase(normalised, "cheltenham")
        || contains_phrase(normalised, "grand national");
    let mentions_football = contains_phrase(normalised, "football")
        || contains_phrase(normalised, "premier league")
        || contains_phrase(normalised, "champions league")
        || contains_phrase(normalised, "any sport");
    mentions_racing && !mentions_football
}

fn detect_qualifying_format(
    normalised: &str,
    min_leg: Option<f64>,
    combined_odds: Option<f64>,
) -> (Format, Option<AccaRules>) {
    let explicit_legs = extract_acca_legs(normalised);
    let is_acca = explicit_legs.is_some()
        || contains_phrase(normalised, "acca")
        || contains_phrase(normalised, "accas")
        || contains_phrase(normalised, "accumulator")
        || contains_phrase(normalised, "accumulators")
        || contains_phrase(normalised, "multi bet")
        || contains_phrase(normalised, "multiple bet");

    if !is_acca {
        return (Format::Single, None);
    }

    // If the email only says "free bet on an acca" while qualifying is a single bet, keep qualifying as Single.
    let single_qual_hint = contains_phrase(normalised, "qualifying single")
        || contains_phrase(normalised, "single bet");
    let acca_reward_only = (contains_phrase(normalised, "acca free bet")
        || contains_phrase(normalised, "free acca"))
        && single_qual_hint;
    if acca_reward_only {
        return (Format::Single, None);
    }

    let legs = explicit_legs.unwrap_or(3).clamp(2, 6);
    let rules = AccaRules {
        legs,
        min_leg: min_leg.unwrap_or(1.0).clamp(1.0, 10_000.0),
        min_combined: combined_odds.unwrap_or(1.0).clamp(1.0, 10_000.0),
        max_leg_gap: None,
        max_gap: None,
        verified_only: false,
    };
    (Format::Accumulator, Some(rules))
}

fn detect_reward_format(
    normalised: &str,
    min_leg: Option<f64>,
    combined_odds: Option<f64>,
) -> (Format, Option<AccaRules>) {
    let reward_is_acca = contains_phrase(normalised, "acca free bet")
        || contains_phrase(normalised, "free acca")
        || contains_phrase(normalised, "free accumulator")
        || contains_phrase(normalised, "free bet to use on an acca")
        || contains_phrase(normalised, "free bet for use on an acca")
        || contains_phrase(normalised, "free bet valid on accas")
        || contains_phrase(normalised, "free bet on an acca");
    if !reward_is_acca {
        return (Format::Single, None);
    }
    let legs = extract_acca_legs(normalised).unwrap_or(3).clamp(2, 6);
    let rules = AccaRules {
        legs,
        min_leg: min_leg.unwrap_or(1.0).clamp(1.0, 10_000.0),
        min_combined: combined_odds.unwrap_or(1.0).clamp(1.0, 10_000.0),
        max_leg_gap: None,
        max_gap: None,
        verified_only: false,
    };
    (Format::Accumulator, Some(rules))
}

fn extract_acca_legs(normalised: &str) -> Option<usize> {
    for (phrase, legs) in [
        ("6 fold", 6usize),
        ("six fold", 6),
        ("6 leg", 6),
        ("6+ leg", 6),
        ("6 selections", 6),
        ("6+ selections", 6),
        ("5 fold", 5),
        ("five fold", 5),
        ("5 leg", 5),
        ("5+ leg", 5),
        ("5 selections", 5),
        ("5+ selections", 5),
        ("4 fold", 4),
        ("four fold", 4),
        ("4 leg", 4),
        ("4+ leg", 4),
        ("4 selections", 4),
        ("4+ selections", 4),
        ("3 fold", 3),
        ("three fold", 3),
        ("treble", 3),
        ("3 leg", 3),
        ("3+ leg", 3),
        ("3 selections", 3),
        ("3+ selections", 3),
        ("3 or more legs", 3),
        ("3 or more selections", 3),
        ("2 fold", 2),
        ("two fold", 2),
        ("double", 2),
        ("2 leg", 2),
        ("2+ leg", 2),
        ("2 selections", 2),
        ("2+ selections", 2),
        ("min 2 legs", 2),
        ("min 3 legs", 3),
        ("min 4 legs", 4),
        ("min 5 legs", 5),
        ("minimum 2 legs", 2),
        ("minimum 3 legs", 3),
        ("minimum 4 legs", 4),
        ("minimum 5 legs", 5),
    ] {
        if contains_phrase(normalised, phrase) {
            return Some(legs);
        }
    }
    None
}

fn compute_score(
    book_matched: bool,
    brand_matched: bool,
    keyword_hits: usize,
    has_qual_stake: bool,
    has_free_stake: bool,
    has_conditions: bool,
) -> u8 {
    let mut score: u16 = 0;
    if book_matched {
        score += 30;
    } else if brand_matched {
        score += 20;
    }
    score += (keyword_hits.min(3) as u16) * 10;
    if has_qual_stake {
        score += 15;
    }
    if has_free_stake {
        score += 15;
    }
    if has_conditions {
        score += 10;
    }
    score.min(100) as u8
}

fn contains_phrase(haystack: &str, needle: &str) -> bool {
    let mut offset = 0usize;
    while let Some(pos) = haystack[offset..].find(needle) {
        let start = offset + pos;
        let end = start + needle.len();
        let left_ok = haystack[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric());
        let right_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_alphanumeric());
        if left_ok && right_ok {
            return true;
        }
        offset = start + 1;
        while offset < haystack.len() && !haystack.is_char_boundary(offset) {
            offset += 1;
        }
    }
    false
}

/// Matches the email sender/content against the user's configured bookmakers first,
/// then against known UK bookmaker brand names.
fn detect_bookmaker(text_lower: &str, books: &[Row<Book>]) -> (Option<String>, Option<String>) {
    for row in books {
        let name_lower = row.value.name.to_ascii_lowercase();
        let compact = compact_alnum(&name_lower);
        if (!name_lower.is_empty() && contains_phrase(text_lower, &name_lower))
            || (compact.len() >= 4 && text_lower.contains(&compact))
            || (!row.id.is_empty() && row.id.len() >= 4 && text_lower.contains(&row.id))
        {
            return (Some(row.id.clone()), Some(row.value.name.clone()));
        }
    }
    const KNOWN_BRANDS: &[(&str, &str)] = &[
        ("bet365", "bet365"),
        ("sky bet", "Sky Bet"),
        ("skybet", "Sky Bet"),
        ("paddy power", "Paddy Power"),
        ("paddypower", "Paddy Power"),
        ("william hill", "William Hill"),
        ("williamhill", "William Hill"),
        ("ladbrokes", "Ladbrokes"),
        ("coral", "Coral"),
        ("betfair", "Betfair"),
        ("betfred", "Betfred"),
        ("unibet", "Unibet"),
        ("betway", "Betway"),
        ("midnite", "Midnite"),
        ("boylesports", "BoyleSports"),
        ("virgin bet", "Virgin Bet"),
        ("virginbet", "Virgin Bet"),
        ("livescore bet", "LiveScore Bet"),
        ("livescorebet", "LiveScore Bet"),
        ("888sport", "888sport"),
        ("betvictor", "BetVictor"),
        ("betmgm", "BetMGM"),
        ("kwiff", "Kwiff"),
        ("parimatch", "Parimatch"),
        ("talksport bet", "talkSPORT BET"),
        ("quinnbet", "QuinnBet"),
        ("tote", "Tote"),
        ("bwin", "bwin"),
    ];
    for &(needle, label) in KNOWN_BRANDS {
        if contains_phrase(text_lower, needle)
            || (needle.len() >= 6 && text_lower.contains(needle))
        {
            return (None, Some(label.to_owned()));
        }
    }
    (None, None)
}

fn compact_alnum(input: &str) -> String {
    input.chars().filter(|ch| ch.is_ascii_alphanumeric()).collect()
}

/// Extracts `(qualifying_count, qualifying_stake, free_count, free_stake)`.
fn extract_counts_and_stakes(text_lower: &str) -> (u8, Option<f64>, u8, Option<f64>) {
    let mut qual_count: u8 = 0;
    let mut qual_stake: Option<f64> = None;
    let mut free_count: u8 = 1;
    let mut free_stake: Option<f64> = None;

    // Look for repeated qualifying stakes like "place 2 x £10" or "bet 3x£5".
    for prefix in ["place ", "bet ", "stake ", "wager "] {
        if let Some((count, amount)) = multiplied_amount_after(text_lower, prefix) {
            qual_count = count;
            qual_stake = Some(amount);
            break;
        }
    }
    if qual_stake.is_none() {
        for trigger in [
            "bet £",
            "bet €",
            "bet $",
            "stake £",
            "stake €",
            "stake $",
            "wager £",
            "place a £",
            "place £",
            "qualifying bet of £",
            "qualify with £",
        ] {
            if let Some(amount) = amount_after(text_lower, trigger) {
                qual_count = 1;
                qual_stake = Some(amount);
                break;
            }
        }
    }

    // Look for repeated free bet rewards like "get 2 x £5 free bets" or "(4 x £5)".
    for prefix in ["get ", "receive ", "claim ", "credited with ", "("] {
        if let Some((count, amount)) = multiplied_amount_after(text_lower, prefix)
            && (prefix != "(" || text_lower.contains("free bet") || text_lower.contains("freebet"))
        {
            free_count = count;
            free_stake = Some(amount);
            break;
        }
    }
    if free_stake.is_none() {
        for trigger in [
            "get a £",
            "get a €",
            "get a $",
            "get £",
            "get €",
            "get $",
            "receive a £",
            "receive £",
            "claim a £",
            "claim £",
            "reward of £",
            "bonus of £",
        ] {
            if let Some(amount) = amount_after(text_lower, trigger) {
                free_stake = Some(amount);
                break;
            }
        }
    }
    if free_stake.is_none() {
        for suffix in [" free bet", " freebet", " bonus bet"] {
            if let Some(amount) = currency_before(text_lower, suffix) {
                free_stake = Some(amount);
                break;
            }
        }
    }

    (qual_count, qual_stake, free_count, free_stake)
}

fn multiplied_amount_after(text: &str, prefix: &str) -> Option<(u8, f64)> {
    let mut offset = 0usize;
    while let Some(pos) = text[offset..].find(prefix) {
        let start = offset + pos + prefix.len();
        let rest = text[start..].trim_start();
        if let Some(count_f) = parse_leading_number(rest)
            && count_f.fract() == 0.0
            && (2.0..=10.0).contains(&count_f)
        {
            let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
            let after_num = rest[digits_len..].trim_start();
            if let Some(after_x) = after_num.strip_prefix('x').or_else(|| after_num.strip_prefix('×')) {
                let after_x = after_x.trim_start();
                if let Some(ch) = after_x.chars().next()
                    && matches!(ch, '£' | '€' | '$')
                {
                    let amount_str = &after_x[ch.len_utf8()..];
                    if let Some(amount) = parse_leading_number(amount_str)
                        && (0.5..=10_000.0).contains(&amount)
                    {
                        return Some((count_f as u8, amount));
                    }
                }
            }
        }
        offset = start;
    }
    None
}

/// Extracts minimum decimal odds (supporting fractional odds like `1/2`, `2/1`, and `evens`).
fn extract_min_odds(text_lower: &str) -> Option<f64> {
    for trigger in [
        "min odds of ",
        "minimum odds of ",
        "min odds ",
        "min. odds ",
        "minimum odds ",
        "odds of at least ",
        "odds >= ",
        "odds of ",
    ] {
        if let Some(val) = odds_after(text_lower, trigger) {
            return Some(val);
        }
    }
    if contains_phrase(text_lower, "evens") {
        return Some(2.0);
    }
    None
}

fn extract_min_leg_odds(text_lower: &str) -> Option<f64> {
    for trigger in [
        "per leg of ",
        "per leg ",
        "per selection of ",
        "per selection ",
        "each leg ",
        "min leg odds ",
    ] {
        if let Some(val) = odds_after(text_lower, trigger) {
            return Some(val);
        }
    }
    // Pattern like "min odds 1.2 per leg" or "1/2 per selection".
    for suffix in [" per leg", " per selection", " each leg"] {
        if let Some(pos) = text_lower.find(suffix) {
            let prefix = text_lower[..pos].trim_end();
            if let Some(token) = prefix.split_whitespace().next_back()
                && let Some(val) = parse_odds_token(token)
            {
                return Some(val);
            }
        }
    }
    None
}

fn extract_combined_odds(text_lower: &str) -> Option<f64> {
    for trigger in [
        "combined odds of ",
        "combined odds ",
        "total odds of ",
        "total odds ",
        "min combined odds ",
        "minimum combined odds ",
    ] {
        if let Some(val) = odds_after(text_lower, trigger) {
            return Some(val);
        }
    }
    None
}

fn extract_reward_min_odds(text_lower: &str) -> Option<f64> {
    for trigger in [
        "free bet min odds ",
        "free bet minimum odds ",
        "free bet at odds of ",
    ] {
        if let Some(val) = odds_after(text_lower, trigger) {
            return Some(val);
        }
    }
    None
}

fn odds_after(text: &str, trigger: &str) -> Option<f64> {
    let pos = text.find(trigger)?;
    let rest = text[pos + trigger.len()..].trim_start();
    let token = rest
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')'))
        .next()?;
    parse_odds_token(token.trim_end_matches('.'))
}

fn parse_odds_token(token: &str) -> Option<f64> {
    let clean = token.trim().trim_matches(['(', ')']);
    if clean.eq_ignore_ascii_case("evens") || clean.eq_ignore_ascii_case("evs") {
        return Some(2.0);
    }
    if let Some((num_s, den_s)) = clean.split_once('/')
        && let (Ok(num), Ok(den)) = (num_s.parse::<f64>(), den_s.parse::<f64>())
        && num > 0.0
        && den > 0.0
    {
        let dec = ((num / den) + 1.0) * 100.0;
        let rounded = dec.round() / 100.0;
        if (1.01..=100.0).contains(&rounded) {
            return Some(rounded);
        }
    }
    let val = parse_leading_number(clean)?;
    (1.01..=100.0).contains(&val).then_some(val)
}

fn amount_after(text: &str, trigger: &str) -> Option<f64> {
    let pos = text.find(trigger)?;
    let rest = &text[pos + trigger.len()..];
    let val = parse_leading_number(rest)?;
    (0.5..=10_000.0).contains(&val).then_some(val)
}

fn currency_before(text: &str, suffix: &str) -> Option<f64> {
    let pos = text.find(suffix)?;
    let prefix = text[..pos].trim_end();
    let idx = prefix.rfind(['£', '€', '$'])?;
    let after_symbol = &prefix[idx + prefix[idx..].chars().next()?.len_utf8()..];
    let val = parse_leading_number(after_symbol.trim_start())?;
    (0.5..=10_000.0).contains(&val).then_some(val)
}

fn parse_leading_number(input: &str) -> Option<f64> {
    let mut end = 0usize;
    let mut saw_dot = false;
    for (idx, ch) in input.char_indices() {
        if ch.is_ascii_digit() {
            end = idx + ch.len_utf8();
        } else if ch == '.' && !saw_dot && end > 0 {
            saw_dot = true;
            end = idx + 1;
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    let slice = input[..end].trim_end_matches('.');
    slice.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::books::Status;

    fn sample_books() -> Vec<Row<Book>> {
        vec![Row {
            id: "paddypower".into(),
            value: Book {
                name: "Paddy Power".into(),
                feed: "paddypower".into(),
                status: Status::Known,
                related_to: None,
                details: Default::default(),
            },
        }]
    }

    #[test]
    fn extracts_single_reload_conditions_and_reward() {
        let keywords = vec!["free bet".into(), "reload".into(), "bet club".into()];
        let FilterOutcome::Matched(hit) = classify_email(
            "Paddy Power <offers@paddypower.com>",
            "Weekend Reload: Bet £10 get £5 Free Bet",
            "Place a £10 qualifying bet on Premier League at min odds 1/2 to receive 2 x £5 free bets.",
            &keywords,
            &sample_books(),
            &FilterRules::default(),
        ) else {
            panic!("expected single reload match");
        };

        assert_eq!(hit.matched_keywords, vec!["free bet", "reload"]);
        assert_eq!(hit.detected_book.as_deref(), Some("paddypower"));
        assert_eq!(hit.qualifying_count, 1);
        assert_eq!(hit.qualifying_stake, Some(10.0));
        assert_eq!(hit.qualifying_format, Format::Single);
        assert!(hit.qualifying_acca.is_none());
        assert_eq!(hit.min_odds, Some(1.5));
        assert_eq!(hit.free_count, 2);
        assert_eq!(hit.free_stake, Some(5.0));
        assert_eq!(hit.reward_format, Format::Single);
        assert!(hit.score >= 80);
    }

    #[test]
    fn extracts_acca_qualifying_with_legs_and_per_leg_odds_and_rejects_bet_builders() {
        let keywords = vec!["free bet".into(), "acca".into(), "bet club".into()];
        let FilterOutcome::Matched(acca) = classify_email(
            "Paddy Power <offers@paddypower.com>",
            "Football Acca Club: Bet £10 get £5 Free Bet",
            "Place £10 on a 4-fold football acca at min odds 1.2 per leg and combined odds 3.0 to get a £5 free bet.",
            &keywords,
            &sample_books(),
            &FilterRules::default(),
        ) else {
            panic!("expected acca match");
        };

        assert_eq!(acca.qualifying_format, Format::Accumulator);
        let rules = acca.qualifying_acca.unwrap();
        assert_eq!(rules.legs, 4);
        assert_eq!(rules.min_leg, 1.2);
        assert_eq!(rules.min_combined, 3.0);
        assert_eq!(acca.reward_format, Format::Single);
        assert_eq!(acca.free_stake, Some(5.0));

        assert_eq!(
            classify_email(
                "Paddy Power <offers@paddypower.com>",
                "Bet £10 on a Bet Builder get £5 Free Bet",
                "Place a £10 Bet Builder on Sunday football for a £5 free bet.",
                &keywords,
                &sample_books(),
                &FilterRules::default(),
            ),
            FilterOutcome::RejectedBetBuilder
        );

        assert_eq!(
            classify_email(
                "Casino <promo@casino.test>",
                "Claim your Free Bet + 50 Free Spins",
                "Wager £10 on live casino roulette for free spins and bonus.",
                &keywords,
                &sample_books(),
                &FilterRules::default(),
            ),
            FilterOutcome::RejectedNonSports
        );
    }

    #[test]
    fn strips_html_cleanly() {
        let cleaned = strip_html("<style>.a{color:red}</style><div>Claim &pound;5 <b>Free Bet</b>!</div>");
        assert!(cleaned.contains("Claim £5"));
        assert!(cleaned.contains("Free Bet"));
        assert!(!cleaned.contains("color:red"));
    }
}
