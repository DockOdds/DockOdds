//! ============================================================================
//! Module:      crate::gmail::parser
//! Purpose:     Email text extraction, keyword matching, and reload-offer parsing.
//! Details:     Decodes Gmail MIME payloads, strips HTML cleanly, matches user
//!              keywords against subject and body, detects bookmakers, and
//!              extracts qualifying/free-bet stakes and minimum odds hints.
//! ============================================================================

use serde::{Deserialize, Serialize};

use crate::{books::Book, gmail::encoding::base64url_decode, store::Row};

/// Maximum characters scanned from a single email body to bound CPU work.
const MAX_SCAN_CHARS: usize = 32_768;

/// Gmail MIME payload node returned by `users.messages.get?format=full`.
#[derive(Debug, Default, Deserialize)]
pub struct MimePart {
    #[serde(default, rename = "mimeType")]
    pub mime_type: String,
    #[serde(default)]
    pub headers: Vec<Header>,
    #[serde(default)]
    pub body: Option<BodyData>,
    #[serde(default)]
    pub parts: Vec<MimePart>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Header {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct BodyData {
    #[serde(default)]
    pub data: Option<String>,
}

/// Extracted offer details from a matching email.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ParsedOffer {
    pub matched_keywords: Vec<String>,
    pub detected_book: Option<String>,
    pub detected_book_name: Option<String>,
    pub qualifying_stake: Option<f64>,
    pub free_stake: Option<f64>,
    pub min_odds: Option<f64>,
}

/// Finds the first header value matching `name` case-insensitively.
pub fn header_value<'a>(part: &'a MimePart, name: &str) -> &'a str {
    part.headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.trim())
        .unwrap_or("")
}

/// Extracts readable plain text from a Gmail MIME tree (preferring `text/plain`, falling back to stripped `text/html`).
pub fn extract_body_text(root: &MimePart) -> String {
    let mut plain = String::new();
    let mut html = String::new();
    collect_parts(root, &mut plain, &mut html, 0);
    let raw = if !plain.trim().is_empty() {
        plain
    } else {
        strip_html(&html)
    };
    collapse_whitespace(&raw, MAX_SCAN_CHARS)
}

fn collect_parts(part: &MimePart, plain: &mut String, html: &mut String, depth: u8) {
    if depth > 8 || (plain.len() >= MAX_SCAN_CHARS && html.len() >= MAX_SCAN_CHARS) {
        return;
    }
    if let Some(data) = part.body.as_ref().and_then(|body| body.data.as_deref())
        && let Some(bytes) = base64url_decode(data)
    {
        let text = String::from_utf8_lossy(&bytes);
        let mime = part.mime_type.to_ascii_lowercase();
        if mime.starts_with("text/plain") && plain.len() < MAX_SCAN_CHARS {
            if !plain.is_empty() {
                plain.push('\n');
            }
            plain.push_str(&text);
        } else if mime.starts_with("text/html") && html.len() < MAX_SCAN_CHARS {
            if !html.is_empty() {
                html.push('\n');
            }
            html.push_str(&text);
        }
    }
    for child in &part.parts {
        collect_parts(child, plain, html, depth + 1);
    }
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

fn collapse_whitespace(input: &str, max_chars: usize) -> String {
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

/// Evaluates an email against configured reload keywords and active bookmakers.
///
/// Returns `Some(ParsedOffer)` if at least one keyword matches; `None` otherwise.
pub fn analyse_email(
    from: &str,
    subject: &str,
    body: &str,
    keywords: &[String],
    books: &[Row<Book>],
) -> Option<ParsedOffer> {
    let combined = format!("{subject}\n{body}");
    let combined_lower = combined.to_ascii_lowercase();
    let mut matched = Vec::new();
    for kw in keywords {
        let needle = kw.trim().to_ascii_lowercase();
        if needle.is_empty() {
            continue;
        }
        if contains_phrase(&combined_lower, &needle) && !matched.iter().any(|m: &String| m.eq_ignore_ascii_case(kw)) {
            matched.push(kw.trim().to_owned());
        }
    }
    if matched.is_empty() {
        return None;
    }

    let search_book_text = format!("{from}\n{subject}\n{body}").to_ascii_lowercase();
    let (detected_book, detected_book_name) = detect_bookmaker(&search_book_text, books);
    let (qualifying_stake, free_stake) = extract_stakes(&combined_lower);
    let min_odds = extract_min_odds(&combined_lower);

    Some(ParsedOffer {
        matched_keywords: matched,
        detected_book,
        detected_book_name,
        qualifying_stake,
        free_stake,
        min_odds,
    })
}

/// Checks whether `needle` appears in `haystack` bounded by non-alphanumeric edges.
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
        if contains_phrase(text_lower, needle) || (needle.len() >= 6 && text_lower.contains(needle)) {
            return (None, Some(label.to_owned()));
        }
    }
    (None, None)
}

fn compact_alnum(input: &str) -> String {
    input.chars().filter(|ch| ch.is_ascii_alphanumeric()).collect()
}

/// Extracts `(qualifying_stake, free_stake)` hints from common reload wording like
/// `"bet £10 get £5 free bet"` or `"£5 free bet"`.
fn extract_stakes(text_lower: &str) -> (Option<f64>, Option<f64>) {
    let mut qual: Option<f64> = None;
    let mut free: Option<f64> = None;

    for trigger in ["bet £", "bet €", "bet $", "stake £", "stake €", "stake $", "wager £", "place a £", "place £"] {
        if let Some(amount) = amount_after(text_lower, trigger) {
            qual = Some(amount);
            break;
        }
    }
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
            free = Some(amount);
            break;
        }
    }
    if free.is_none() {
        for suffix in [" free bet", " freebet", " bonus bet"] {
            if let Some(amount) = currency_before(text_lower, suffix) {
                free = Some(amount);
                break;
            }
        }
    }
    (qual, free)
}

/// Extracts minimum decimal odds hints like `"min odds 2.0"`, `"odds of 1.5"`, or `"evens"`.
fn extract_min_odds(text_lower: &str) -> Option<f64> {
    for trigger in [
        "min odds ",
        "min. odds ",
        "minimum odds ",
        "min odds of ",
        "minimum odds of ",
        "odds of at least ",
        "odds >= ",
    ] {
        if let Some(pos) = text_lower.find(trigger) {
            let rest = text_lower[pos + trigger.len()..].trim_start();
            if rest.starts_with("evens") || rest.starts_with("evs") {
                return Some(2.0);
            }
            if let Some(val) = parse_leading_number(rest)
                && (1.01..=100.0).contains(&val)
            {
                return Some(val);
            }
        }
    }
    if contains_phrase(text_lower, "evens") {
        return Some(2.0);
    }
    None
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
    fn extracts_keywords_bookmaker_stakes_and_min_odds() {
        let keywords = vec!["free bet".into(), "reload".into(), "bet club".into()];
        let hit = analyse_email(
            "Paddy Power <offers@paddypower.com>",
            "Weekend Reload: Bet £10 get £5 Free Bet",
            "Place a £10 qualifying bet on Premier League at min odds 2.0 to receive a £5 free bet.",
            &keywords,
            &sample_books(),
        )
        .unwrap();

        assert_eq!(hit.matched_keywords, vec!["free bet", "reload"]);
        assert_eq!(hit.detected_book.as_deref(), Some("paddypower"));
        assert_eq!(hit.detected_book_name.as_deref(), Some("Paddy Power"));
        assert_eq!(hit.qualifying_stake, Some(10.0));
        assert_eq!(hit.free_stake, Some(5.0));
        assert_eq!(hit.min_odds, Some(2.0));
    }

    #[test]
    fn ignores_non_matching_emails_and_strips_html() {
        let keywords = vec!["free bet".into(), "reload".into()];
        assert!(
            analyse_email(
                "News <news@example.com>",
                "Weekly newsletter",
                "Here is your receipt for £12.50.",
                &keywords,
                &sample_books()
            )
            .is_none()
        );

        let cleaned = strip_html("<style>.a{color:red}</style><div>Claim &pound;5 <b>Free Bet</b>!</div>");
        assert!(cleaned.contains("Claim £5"));
        assert!(cleaned.contains("Free Bet"));
        assert!(!cleaned.contains("color:red"));
    }
}
