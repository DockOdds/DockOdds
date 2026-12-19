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
const MAX_SCAN_CHARS: usize = 96_000;
/// Maximum distinct reload offers extracted from a single multi-offer email.
const MAX_OFFERS_PER_EMAIL: usize = 12;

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

/// One worthwhile reload offer extracted from a section of an email.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedOffer {
    pub title: String,
    pub snippet: String,
    pub offer: ParsedOffer,
}

/// Aggregate result of scanning all sections of an email for reload offers.
#[derive(Clone, Debug, PartialEq)]
pub struct EmailClassification {
    pub offers: Vec<ExtractedOffer>,
    pub skipped_bet_builder: usize,
    pub skipped_non_sports: usize,
    pub skipped_format: usize,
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

/// Strips HTML tags, style/script/head/comment blocks, preserves block/card
/// newlines so lower offers stay separated, and decodes common HTML entities.
pub fn strip_html(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len().min(MAX_SCAN_CHARS));
    let mut i = 0usize;
    let mut in_tag = false;
    let mut prev_space = true;
    let mut newline_run = 0u8;

    let push_newline = |out: &mut String, count: u8, newline_run: &mut u8, prev_space: &mut bool| {
        while *newline_run < count {
            out.push('\n');
            *newline_run += 1;
        }
        *prev_space = true;
    };

    while i < bytes.len() && out.len() < MAX_SCAN_CHARS {
        if !in_tag && bytes[i] == b'<' {
            let slice = &lower[i..];
            if slice.starts_with("<!--") {
                if let Some(end) = slice.find("-->") {
                    i += end + 3;
                    continue;
                }
            } else if slice.starts_with("<style") {
                if let Some(end) = slice.find("</style>") {
                    i += end + 8;
                    continue;
                }
            } else if slice.starts_with("<script") {
                if let Some(end) = slice.find("</script>") {
                    i += end + 9;
                    continue;
                }
            } else if slice.starts_with("<head")
                && slice.as_bytes().get(5).is_some_and(|b| *b == b'>' || b.is_ascii_whitespace())
                && let Some(end) = slice.find("</head>")
            {
                i += end + 7;
                continue;
            }

            if is_major_block_tag(slice) {
                push_newline(&mut out, 2, &mut newline_run, &mut prev_space);
            } else if is_line_break_tag(slice) {
                push_newline(&mut out, 1, &mut newline_run, &mut prev_space);
            } else if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            in_tag = true;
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
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
            newline_run = 0;
        }
        i += ch.len_utf8();
    }
    decode_html_entities(&out)
}

fn is_major_block_tag(lower_slice: &str) -> bool {
    const MAJOR_PREFIXES: &[&str] = &[
        "</table>",
        "</tr>",
        "</div>",
        "</p>",
        "</section>",
        "</article>",
        "</h1>",
        "</h2>",
        "</h3>",
        "</h4>",
        "</h5>",
        "</h6>",
        "</li>",
        "<hr",
    ];
    MAJOR_PREFIXES
        .iter()
        .any(|prefix| lower_slice.starts_with(prefix))
}

fn is_line_break_tag(lower_slice: &str) -> bool {
    lower_slice.starts_with("<br")
        || lower_slice.starts_with("</td>")
        || lower_slice.starts_with("</th>")
}

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&amp;", "&")
        .replace("&pound;", "£")
        .replace("&#163;", "£")
        .replace("&#xa3;", "£")
        .replace("&#xA3;", "£")
        .replace("&euro;", "€")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&rsquo;", "'")
        .replace("&lsquo;", "'")
        .replace("&ndash;", "-")
        .replace("&mdash;", "-")
        .replace("&times;", "x")
}

/// Normalises line breaks and horizontal whitespace while preserving paragraph/card
/// boundaries (`\n` and `\n\n`), bounded to `max_chars`.
pub fn normalise_body_lines(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_chars));
    let mut blank_pending = false;

    for raw_line in input.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        let mut line = String::new();
        let mut prev_space = true;
        for ch in raw_line.chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    line.push(' ');
                    prev_space = true;
                }
            } else {
                line.push(ch);
                prev_space = false;
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !out.is_empty() {
                blank_pending = true;
            }
            continue;
        }
        let sep = if out.is_empty() {
            ""
        } else if blank_pending {
            "\n\n"
        } else {
            "\n"
        };
        if out.len() + sep.len() + trimmed.len() > max_chars {
            let remaining = max_chars.saturating_sub(out.len() + sep.len());
            if remaining == 0 {
                break;
            }
            out.push_str(sep);
            for ch in trimmed.chars() {
                if out.len() + ch.len_utf8() > max_chars {
                    break;
                }
                out.push(ch);
            }
            break;
        }
        out.push_str(sep);
        out.push_str(trimmed);
        blank_pending = false;
    }
    out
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

/// Scans all sections of an email (top to bottom) so multi-offer newsletters and
/// digests yield every worthwhile single/acca offer even when bet builders, casino
/// banners, or legal footers also appear elsewhere in the same email.
pub fn extract_offers_from_email(
    from: &str,
    subject: &str,
    body: &str,
    keywords: &[String],
    books: &[Row<Book>],
    rules: &FilterRules,
) -> EmailClassification {
    let from_subject_lower = format!("{} {}", from.to_ascii_lowercase(), subject.to_ascii_lowercase());
    let email_book = detect_bookmaker(&from_subject_lower, books);
    let subject_clean = collapse_whitespace(subject, 200);

    let sections = segment_offer_blocks(body, books);
    let mut classification = EmailClassification {
        offers: Vec::new(),
        skipped_bet_builder: 0,
        skipped_non_sports: 0,
        skipped_format: 0,
    };

    if sections.len() > 1 {
        let mut seen_fingerprints: Vec<OfferFingerprint> = Vec::new();
        for section in &sections {
            if is_legal_footer_noise(section) || is_terms_or_faq_noise(section) {
                continue;
            }
            match classify_block(
                section,
                "",
                &email_book,
                keywords,
                books,
                rules,
            ) {
                FilterOutcome::Matched(parsed) => {
                    // Require at least one concrete stake or reward amount on sub-sections so
                    // T&C / FAQ paragraphs or stray footer mentions never become phantom cards.
                    let substantive =
                        parsed.qualifying_stake.is_some() || parsed.free_stake.is_some();
                    if !substantive {
                        continue;
                    }
                    let title = derive_section_title(section, &subject_clean, &parsed);
                    let snippet = collapse_whitespace(section, 240);
                    let fp = OfferFingerprint::from_offer(&parsed);
                    if let Some(pos) = seen_fingerprints.iter().position(|existing| *existing == fp) {
                        if parsed.score > classification.offers[pos].offer.score {
                            classification.offers[pos] = ExtractedOffer {
                                title,
                                snippet,
                                offer: *parsed,
                            };
                        }
                        continue;
                    }
                    if classification.offers.len() < MAX_OFFERS_PER_EMAIL {
                        seen_fingerprints.push(fp);
                        classification.offers.push(ExtractedOffer {
                            title,
                            snippet,
                            offer: *parsed,
                        });
                    }
                }
                FilterOutcome::RejectedBetBuilder => classification.skipped_bet_builder += 1,
                FilterOutcome::RejectedNonSports => classification.skipped_non_sports += 1,
                FilterOutcome::RejectedFormat => classification.skipped_format += 1,
                FilterOutcome::NoMatch => {}
            }
        }
        if !classification.offers.is_empty()
            || classification.skipped_bet_builder > 0
            || classification.skipped_non_sports > 0
            || classification.skipped_format > 0
        {
            return classification;
        }
    }

    // Single-offer email or split subject/body fallback: evaluate subject + body together.
    let combined = format!("{subject}\n{body}");
    match classify_block(&combined, from, &email_book, keywords, books, rules) {
        FilterOutcome::Matched(parsed) => {
            let title = if subject_clean.is_empty() {
                derive_section_title(body, "(No subject)", &parsed)
            } else {
                subject_clean
            };
            let snippet = collapse_whitespace(body, 240);
            classification.offers.push(ExtractedOffer {
                title,
                snippet,
                offer: *parsed,
            });
        }
        FilterOutcome::RejectedBetBuilder => classification.skipped_bet_builder += 1,
        FilterOutcome::RejectedNonSports => classification.skipped_non_sports += 1,
        FilterOutcome::RejectedFormat => classification.skipped_format += 1,
        FilterOutcome::NoMatch => {}
    }
    classification
}

/// Classifies an email against keywords, format rules (singles/accas only, no bet builders),
/// and bookmakers, returning the top structured offer when matched.
#[cfg(test)]
pub fn classify_email(
    from: &str,
    subject: &str,
    body: &str,
    keywords: &[String],
    books: &[Row<Book>],
    rules: &FilterRules,
) -> FilterOutcome {
    let result = extract_offers_from_email(from, subject, body, keywords, books, rules);
    if let Some(first) = result.offers.into_iter().next() {
        FilterOutcome::Matched(Box::new(first.offer))
    } else if result.skipped_bet_builder > 0 {
        FilterOutcome::RejectedBetBuilder
    } else if result.skipped_non_sports > 0 {
        FilterOutcome::RejectedNonSports
    } else if result.skipped_format > 0 {
        FilterOutcome::RejectedFormat
    } else {
        FilterOutcome::NoMatch
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OfferFingerprint {
    book: Option<String>,
    qual_format: Format,
    qual_count: u8,
    qual_stake_p: Option<i64>,
    free_count: u8,
    free_stake_p: Option<i64>,
    acca_legs: Option<usize>,
    min_odds_bp: Option<i64>,
}

impl OfferFingerprint {
    fn from_offer(o: &ParsedOffer) -> Self {
        Self {
            book: o.detected_book.clone().or_else(|| o.detected_book_name.clone()),
            qual_format: o.qualifying_format,
            qual_count: o.qualifying_count,
            qual_stake_p: o.qualifying_stake.map(|v| (v * 100.0).round() as i64),
            free_count: o.free_count,
            free_stake_p: o.free_stake.map(|v| (v * 100.0).round() as i64),
            acca_legs: o.qualifying_acca.map(|a| a.legs),
            min_odds_bp: o.min_odds.map(|v| (v * 100.0).round() as i64),
        }
    }
}

/// Splits an email body into logical promo cards/sections so offers lower down are
/// classified independently without being poisoned by earlier Bet Builder or Casino cards.
fn segment_offer_blocks(body: &str, books: &[Row<Book>]) -> Vec<String> {
    let cleaned = normalise_body_lines(body, MAX_SCAN_CHARS);
    if cleaned.is_empty() {
        return Vec::new();
    }

    // Step 1: split on blank lines and explicit horizontal dividers.
    let mut raw_chunks: Vec<String> = Vec::new();
    for para in cleaned.split("\n\n") {
        let mut current_lines: Vec<&str> = Vec::new();
        for line in para.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if is_divider_line(trimmed) {
                if !current_lines.is_empty() {
                    raw_chunks.push(current_lines.join("\n"));
                    current_lines.clear();
                }
                continue;
            }
            // Split line-by-line offer lists inside a single paragraph when a new offer clearly begins.
            if !current_lines.is_empty()
                && (starts_new_list_item(trimmed)
                    || (starts_distinct_offer_line(trimmed, books)
                        && block_has_offer_substance(&current_lines.join(" "))))
            {
                raw_chunks.push(current_lines.join("\n"));
                current_lines.clear();
            }
            current_lines.push(trimmed);
        }
        if !current_lines.is_empty() {
            raw_chunks.push(current_lines.join("\n"));
        }
    }

    // Step 2: merge short card titles into the following card, and merge continuation
    // lines (like T&Cs or reward follow-up lines) into the preceding card.
    let mut blocks: Vec<String> = Vec::new();
    let mut pending_heading: Option<String> = None;

    for chunk in raw_chunks {
        let chunk_lower = chunk.to_ascii_lowercase();
        let starts_offer = starts_distinct_offer_line(&chunk, books);
        let is_footer = is_legal_footer_noise(&chunk);

        if is_footer {
            if let Some(heading) = pending_heading.take() {
                blocks.push(heading);
            }
            blocks.push(chunk);
            continue;
        }

        if let Some(heading) = pending_heading.take() {
            let combined = format!("{heading}\n{chunk}");
            blocks.push(combined);
            continue;
        }

        // Short card heading (e.g. "Weekend Acca Club" or "Sunday Reload") with no stake/odds yet:
        // attach it to the very next block so the card keeps its heading and keywords.
        let has_money_or_odds = chunk_lower.contains('£')
            || chunk_lower.contains('€')
            || chunk_lower.contains('$')
            || extract_min_odds(&chunk_lower).is_some();
        if !has_money_or_odds && chunk.len() <= 85 && !chunk.contains('\n') && !chunk.ends_with('.') {
            pending_heading = Some(chunk);
            continue;
        }

        // If the previous block exists and this chunk is purely a continuation (e.g. "You will
        // receive 2 x £5 free bets" or "Min odds 1/2" with no new qualifying/promo start), merge it.
        if let Some(last) = blocks.last_mut()
            && !starts_offer
            && !is_legal_footer_noise(last)
            && last.len() + chunk.len() < 1_400
            && is_continuation_chunk(&chunk_lower, last)
        {
            last.push('\n');
            last.push_str(&chunk);
            continue;
        }

        blocks.push(chunk);
    }

    if let Some(heading) = pending_heading {
        blocks.push(heading);
    }
    blocks
}

fn is_divider_line(line: &str) -> bool {
    line.len() >= 3
        && line
            .chars()
            .all(|ch| matches!(ch, '-' | '=' | '*' | '_' | '•' | '·' | '—' | '–'))
}

fn starts_new_list_item(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with(['•', '▪', '▸', '►', '★', '☆'])
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
    {
        return true;
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=2).contains(&digits) {
        let rest = &trimmed[digits..];
        if rest.starts_with(". ") || rest.starts_with(") ") {
            return true;
        }
    }
    false
}

fn block_has_offer_substance(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let has_money = lower.contains('£') || lower.contains('€') || lower.contains('$');
    let has_promo_word = lower.contains("free bet")
        || lower.contains("freebet")
        || lower.contains("bonus bet")
        || lower.contains("free spins")
        || lower.contains("money back")
        || lower.contains("risk free")
        || lower.contains("bet builder")
        || lower.contains("acca")
        || lower.contains("bet club")
        || lower.contains("reload");
    has_money || has_promo_word
}

fn starts_distinct_offer_line(chunk: &str, books: &[Row<Book>]) -> bool {
    let lower = chunk.to_ascii_lowercase();
    let first_line = lower.lines().next().unwrap_or(&lower);
    let normalised = first_line.replace(['-', '–', '—'], " ");

    const NEW_OFFER_TRIGGERS: &[&str] = &[
        "bet £",
        "bet €",
        "bet $",
        "place £",
        "place a £",
        "place 2",
        "place 3",
        "place 4",
        "place 5",
        "stake £",
        "wager £",
        "bet & get",
        "bet and get",
        "money back",
        "risk free",
        "acca club",
        "acca insurance",
        "bet club",
        "weekend reload",
        "free spins",
        "casino bonus",
        "live casino",
        "bet builder",
        "requestabet",
        "pickyourpunt",
        "build a bet",
        "price boost",
        "odds boost",
    ];
    if NEW_OFFER_TRIGGERS
        .iter()
        .any(|trigger| normalised.contains(trigger) || lower.starts_with(trigger))
    {
        return true;
    }

    // A line starting with a bookmaker name followed by ":" or "-" (e.g. "Coral: Bet £10...")
    let (book_id, brand) = detect_bookmaker(first_line, books);
    (book_id.is_some() || brand.is_some())
        && (first_line.contains(':')
            || first_line.contains(" - ")
            || block_has_offer_substance(first_line))
}

fn is_continuation_chunk(chunk_lower: &str, prev_block: &str) -> bool {
    let prev_lower = prev_block.to_ascii_lowercase();
    let (_, prev_qual, _, prev_free) = extract_counts_and_stakes(&prev_lower);
    let (_, cur_qual, _, cur_free) = extract_counts_and_stakes(chunk_lower);

    // Continuation if current chunk adds missing reward or odds/T&Cs without starting a new bet stake.
    if cur_qual.is_none() && (cur_free.is_some() && prev_free.is_none()) {
        return true;
    }
    if cur_qual.is_none()
        && cur_free.is_none()
        && (extract_min_odds(chunk_lower).is_some()
            || extract_min_leg_odds(chunk_lower).is_some()
            || extract_combined_odds(chunk_lower).is_some()
            || chunk_lower.contains("qualify")
            || chunk_lower.contains("credited")
            || chunk_lower.contains("valid until")
            || chunk_lower.contains("expires")
            || chunk_lower.contains("opt in"))
    {
        return prev_qual.is_some() || prev_free.is_some() || block_has_offer_substance(&prev_lower);
    }
    false
}

fn is_legal_footer_noise(section: &str) -> bool {
    let lower = section.to_ascii_lowercase();
    let footer_markers = [
        "unsubscribe",
        "begambleaware",
        "gambleaware",
        "gamcare",
        "gamstop",
        "privacy policy",
        "manage preferences",
        "registered in gibraltar",
        "registered in malta",
        "licensed and regulated by the gambling commission",
        "please gamble responsibly",
    ];
    let has_footer = footer_markers.iter().any(|m| lower.contains(m));
    if !has_footer {
        return false;
    }
    // Only treat as pure footer noise if it has no concrete qualifying+reward stakes.
    let (_, q, _, f) = extract_counts_and_stakes(&lower);
    q.is_none() && f.is_none()
}

/// Filters out T&C / FAQ fine-print blocks (e.g. "Selected cust only...", "4. What can I do
/// with the Free Bet Token?", "Remember to use your Free Bet within 7 days") so they don't
/// spawn duplicate or empty cards alongside the actual offer above.
fn is_terms_or_faq_noise(section: &str) -> bool {
    let lower = section.to_ascii_lowercase();
    let trimmed = lower.trim_start_matches(['•', '▪', '▸', '-', '*', ' ']);
    const FAQ_OR_TC_STARTS: &[&str] = &[
        "selected cust",
        "selected customers only",
        "18+",
        "18+.",
        "t&cs apply",
        "terms & conditions",
        "terms and conditions",
        "significant terms",
        "full terms",
        "important terms",
        "general terms",
        "remember to use your free bet",
        "what can i do with",
        "how do i use",
        "how to use your free bet",
        "frequently asked",
    ];
    const FAQ_CONTAINS: &[&str] = &[
        "what can i do with the free bet",
        "remember to use your free bet token",
        "free bet token within 7 days",
        "or it will expire",
        "max stakes apply",
        "max win:",
        "selected cust only",
    ];
    let looks_like_tc = FAQ_OR_TC_STARTS.iter().any(|p| trimmed.starts_with(p))
        || FAQ_CONTAINS.iter().any(|m| lower.contains(m));
    if !looks_like_tc {
        return false;
    }
    let (_, q, _, f) = extract_counts_and_stakes(&lower);
    // Genuine T&C / FAQ boilerplate has no new qualifying bet + free bet pair.
    q.is_none() || f.is_none()
}

fn derive_section_title(section: &str, email_subject: &str, parsed: &ParsedOffer) -> String {
    for raw_line in section.lines() {
        let cleaned = raw_line
            .trim()
            .trim_start_matches(['•', '▪', '▸', '►', '-', '*', '[', '(', ' '])
            .trim_end_matches([']', ')', '|', ' '])
            .trim();
        if cleaned.len() < 6
            || cleaned.starts_with("http://")
            || cleaned.starts_with("https://")
            || cleaned.contains("://")
            || is_divider_line(cleaned)
        {
            continue;
        }
        if cleaned.len() <= 110 {
            return cleaned.to_owned();
        }
        let short = collapse_whitespace(cleaned, 100);
        if !short.is_empty() {
            return short;
        }
    }
    if let Some(book) = parsed.detected_book_name.as_deref() {
        return format!("{book} — {email_subject}");
    }
    email_subject.to_owned()
}

fn classify_block(
    block: &str,
    from: &str,
    fallback_book: &(Option<String>, Option<String>),
    keywords: &[String],
    books: &[Row<Book>],
    rules: &FilterRules,
) -> FilterOutcome {
    let combined_lower = block.to_ascii_lowercase();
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

    let (block_book, block_brand) = detect_bookmaker(&combined_lower, books);
    let (detected_book, detected_book_name) = if block_book.is_some() || block_brand.is_some() {
        (block_book, block_brand)
    } else if !from.is_empty() {
        let sender_and_text = format!("{} {}", from.to_ascii_lowercase(), combined_lower);
        let from_match = detect_bookmaker(&sender_and_text, books);
        if from_match.0.is_some() || from_match.1.is_some() {
            from_match
        } else {
            fallback_book.clone()
        }
    } else {
        fallback_book.clone()
    };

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

/// Returns `true` when `term` appears positively in `normalised` (ignoring explicit
/// exclusion clauses like "excludes bet builders" or "bet builders do not qualify").
fn has_positive_term(normalised: &str, term: &str) -> bool {
    const EXCLUSION_BEFORE: &[&str] = &[
        "excludes ",
        "excluding ",
        "except ",
        "no ",
        "not valid on ",
        "not valid for ",
        "not eligible on ",
        "cannot be used on ",
        "can't be used on ",
        "does not include ",
        "do not include ",
    ];
    const EXCLUSION_AFTER: &[&str] = &[
        " excluded",
        " are excluded",
        " do not qualify",
        " does not qualify",
        " will not qualify",
        " do not count",
        " will not count",
        " not eligible",
        " are not eligible",
        " not included",
        " are not included",
    ];

    let mut offset = 0usize;
    while let Some(pos) = normalised[offset..].find(term) {
        let start = offset + pos;
        let end = start + term.len();
        let left_ok = normalised[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric());
        let right_ok = normalised[end..]
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_alphanumeric() || ch == 's');
        if left_ok && right_ok {
            let mut before_start = start.saturating_sub(48);
            while before_start < start && !normalised.is_char_boundary(before_start) {
                before_start += 1;
            }
            let before_window = &normalised[before_start..start];
            let after_start = if normalised[end..].starts_with('s') {
                end + 1
            } else {
                end
            };
            let mut after_end = (after_start + 32).min(normalised.len());
            while after_end > after_start && !normalised.is_char_boundary(after_end) {
                after_end -= 1;
            }
            let after_window = &normalised[after_start..after_end];
            let excluded_before = EXCLUSION_BEFORE
                .iter()
                .any(|marker| before_window.contains(marker));
            let excluded_after = EXCLUSION_AFTER
                .iter()
                .any(|marker| after_window.starts_with(marker));
            if !excluded_before && !excluded_after {
                return true;
            }
        }
        offset = start + 1;
        while offset < normalised.len() && !normalised.is_char_boundary(offset) {
            offset += 1;
        }
    }
    false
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
        .any(|term| has_positive_term(normalised, term))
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
        .any(|term| has_positive_term(normalised, term))
    {
        return true;
    }
    const RACING_EXPLICIT_TERMS: &[&str] = &[
        "horse racing",
        "greyhounds",
        "greyhound racing",
        "your horse",
        "racecard",
        "finishes 2nd",
        "finishes 3rd",
        "finish 2nd",
        "2nd, 3rd",
        "2nd or 3rd",
        "beaten by a neck",
        "beaten by a head",
        "beaten by a length",
        "non runner",
        "furlong",
        "steeplechase",
        "hurdle",
        "flat racing",
        "jump racing",
        "all weather racing",
        "uk & irish racing",
        "uk and irish racing",
        "cheltenham",
        "grand national",
        "ascot",
        "kempton",
        "aintree",
        "newmarket",
        "epsom",
        "goodwood",
        "haydock",
        "sandown",
        "newbury",
        "doncaster",
        "lingfield",
        "wolverhampton",
        "leopardstown",
        "punchestown",
        "curragh",
        "chepstow",
        "fontwell",
        "plumpton",
        "uttoxeter",
        "wincanton",
        "musselburgh",
        "catterick",
        "fakenham",
        "southwell",
    ];
    let mentions_racing = RACING_EXPLICIT_TERMS
        .iter()
        .any(|term| has_positive_term(normalised, term));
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
            "deposit & bet £",
            "deposit and bet £",
            "stake £",
            "stake €",
            "stake $",
            "staked £",
            "spend £",
            "wager £",
            "place a £",
            "place £",
            "min stake £",
            "minimum stake £",
            "qualifying bet of £",
            "qualifying stake of £",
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
            "unlock a £",
            "unlock £",
            "earn a £",
            "earn £",
            "here's a £",
            "here’s a £",
            "heres a £",
            "up to £",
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
        for suffix in [
            " in free bets",
            " free bet token",
            " free bets",
            " free bet",
            " freebet",
            " in bonus bets",
            " bonus bet",
        ] {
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

    #[test]
    fn extracts_multiple_worthwhile_offers_lower_down_ignoring_bet_builder_and_casino_blocks() {
        let html = r#"
            <html><head><style>.hero { color: #fff; }</style></head><body>
            <!--[if mso]><table><tr><td>Outlook filler</td></tr></table><![endif]-->
            <div class="card">
                <h2>Sunday Bet Builder Special</h2>
                <p>Bet &pound;10 on a Premier League Bet Builder and get a &pound;5 Free Bet.</p>
            </div>
            <div class="card">
                <h2>Weekend Football Reload</h2>
                <p>Place a &pound;10 qualifying single bet on Premier League at min odds 1/2 to get a &pound;5 Free Bet.</p>
            </div>
            <div class="card">
                <h2>Weekly Acca Club</h2>
                <p>Place &pound;20 on a 4-fold football acca at min odds 1.2 per leg and combined odds 3.0 to receive a &pound;10 Free Bet.</p>
            </div>
            <div class="card">
                <h2>Live Casino Bonus</h2>
                <p>Wager &pound;10 on Live Roulette for a &pound;5 Free Bet and 50 Free Spins.</p>
            </div>
            <div class="footer">
                <p>18+ BeGambleAware. Free spins, Bet Builders, and T&amp;Cs apply. Unsubscribe anytime.</p>
            </div>
            </body></html>
        "#;
        let body = strip_html(html);
        let keywords = vec!["free bet".into(), "reload".into(), "acca".into()];
        let res = extract_offers_from_email(
            "Paddy Power <offers@paddypower.com>",
            "Your Weekend Offers Inside",
            &body,
            &keywords,
            &sample_books(),
            &FilterRules::default(),
        );

        assert_eq!(res.skipped_bet_builder, 1);
        assert_eq!(res.skipped_non_sports, 1);
        assert_eq!(res.offers.len(), 2);

        assert_eq!(res.offers[0].title, "Weekend Football Reload");
        assert_eq!(res.offers[0].offer.qualifying_format, Format::Single);
        assert_eq!(res.offers[0].offer.qualifying_stake, Some(10.0));
        assert_eq!(res.offers[0].offer.free_stake, Some(5.0));
        assert_eq!(res.offers[0].offer.min_odds, Some(1.5));
        assert_eq!(res.offers[0].offer.detected_book.as_deref(), Some("paddypower"));

        assert_eq!(res.offers[1].title, "Weekly Acca Club");
        assert_eq!(res.offers[1].offer.qualifying_format, Format::Accumulator);
        assert_eq!(res.offers[1].offer.qualifying_stake, Some(20.0));
        assert_eq!(res.offers[1].offer.free_stake, Some(10.0));
        let acca = res.offers[1].offer.qualifying_acca.unwrap();
        assert_eq!(acca.legs, 4);
        assert_eq!(acca.min_leg, 1.2);
        assert_eq!(acca.min_combined, 3.0);
    }

    #[test]
    fn multi_bookmaker_roundup_detects_each_bookie_and_allows_bet_builder_exclusions() {
        let mut books = sample_books();
        books.push(Row {
            id: "coral".into(),
            value: Book {
                name: "Coral".into(),
                feed: "coral".into(),
                status: Status::Known,
                related_to: None,
                details: Default::default(),
            },
        });
        let body = "\
Coral: Bet £10 on any Football Single at min odds 1.50 to get a £5 Free Bet. Bet Builders do not qualify.\n\n\
Paddy Power: Bet £25 on a 3-fold football acca at combined odds 2.5 to get a £10 Free Bet. Excludes Bet Builders and Free Spins.\n\n\
Sky Bet: Bet £10 on a RequestABet to get a £5 Free Bet.";
        let keywords = vec!["free bet".into(), "acca".into()];
        let res = extract_offers_from_email(
            "Daily Roundup <digest@example.test>",
            "Today's Reloads",
            body,
            &keywords,
            &books,
            &FilterRules::default(),
        );
        assert_eq!(res.skipped_bet_builder, 1);
        assert_eq!(res.offers.len(), 2);
        assert_eq!(res.offers[0].offer.detected_book.as_deref(), Some("coral"));
        assert_eq!(res.offers[0].offer.qualifying_stake, Some(10.0));
        assert_eq!(res.offers[1].offer.detected_book.as_deref(), Some("paddypower"));
        assert_eq!(res.offers[1].offer.qualifying_stake, Some(25.0));
    }

    #[test]
    fn rejects_ascot_racing_and_ignores_tc_or_faq_blocks() {
        let keywords = vec!["free bet".into(), "money back".into()];
        let ascot = extract_offers_from_email(
            "BetMGM <offers@betmgm.co.uk>",
            "Ascot Money Back",
            "MONEY BACK AS A FREE BET ON LOSING 14:20 ASCOT BETS\n\nSelected cust only. Bet on selected event only for Money Back as a Free Bet. Max stakes apply. Each way excluded. Max win: £5k. Min odds 1/2.",
            &keywords,
            &sample_books(),
            &FilterRules::default(),
        );
        assert_eq!(ascot.offers.len(), 0);
        assert_eq!(ascot.skipped_non_sports, 1);

        let horse_and_faq = extract_offers_from_email(
            "LiveScore Bet <offers@livescorebet.com>",
            "Money back if 2nd, 3rd or 4th",
            "MONEY BACK AS A FREE BET IF YOUR HORSE FINISHES 2ND, 3RD OR 4TH\n\n- Remember to use your Free Bet Token within 7 days or it will expire. 4. What can I do with the Free Bet Token?",
            &keywords,
            &sample_books(),
            &FilterRules::default(),
        );
        assert_eq!(horse_and_faq.offers.len(), 0);
        assert_eq!(horse_and_faq.skipped_non_sports, 1);
    }
}
