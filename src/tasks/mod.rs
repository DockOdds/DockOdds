//! ============================================================================
//! Module:      crate::tasks
//! Purpose:     Offer to-dos, single/multi-bet batch creation, and validation.
//! Details:     Stores pending qualifying and free-bet tasks, links optional
//!              saved offer deadlines, and creates batch to-dos atomically.
//! ============================================================================

mod requirements;

pub use requirements::{AccaRules, Filters, Plan};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::NaiveDate;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{
    books,
    calculator::{Mode, pence, valid_boost_pct},
    server::{Error, Result, Shared},
    settings::valid_stake,
    store::{self, Row},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Single,
    Accumulator,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Task {
    pub book: String,
    pub title: String,
    pub mode: Mode,
    pub stake: Option<f64>,
    #[serde(default)]
    pub format: Format,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acca: Option<AccaRules>,
    // A shared batch title may mention the qualifying acca even on a single reward.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mixed_formats: bool,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub plan: Plan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub club_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_label: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Offer {
    book: String,
    title: String,
    terms: String,
    expiry: Option<NaiveDate>,
    confirmed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Details {
    #[serde(flatten)]
    pub task: Task,
    pub offer: Option<Offer>,
}

impl Format {
    /// An omitted accumulator configuration preserves the original single-bet input.
    fn for_rules(rules: Option<AccaRules>) -> Self {
        if rules.is_some() {
            Self::Accumulator
        } else {
            Self::Single
        }
    }
}

impl Details {
    pub(crate) fn load(db: &Connection, task: Task) -> Result<Self> {
        let offer = match &task.plan.offer_id {
            Some(id) => store::get(db, "offer", id)?,
            None => None,
        };
        Ok(Self { task, offer })
    }

    pub fn deadline(&self) -> Option<NaiveDate> {
        [
            self.task.plan.due,
            self.offer.as_ref().and_then(|offer| offer.expiry),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Checks single-bet format against the built-in league table (unit tests only).
    #[cfg(test)]
    pub fn require_single(&self) -> Result<()> {
        self.require_with(Format::Single, |id| {
            crate::football::league_name(id).is_some()
        })
    }

    /// Checks single-bet format, linked offer consistency, and league membership in SQLite.
    pub fn require_single_in(&self, db: &Connection) -> Result<()> {
        self.require_format_in(db, Format::Single)
    }

    /// Check the requested format, linked offer, league and all stored price limits.
    pub fn require_format_in(&self, db: &Connection, format: Format) -> Result<()> {
        self.require_with(format, |id| {
            crate::football::find_league(db, id)
                .ok()
                .flatten()
                .is_some()
        })
    }

    /// Validate common task terms before allowing either matcher to use them.
    fn require_with(&self, format: Format, allowed: impl Fn(&str) -> bool) -> Result<()> {
        if self.task.format != format || self.task.mode == Mode::Manual {
            return Err(Error::bad("This to-do requires a different bet format."));
        }
        if self.task.mode == Mode::Boost
            && !self.task.plan.boost_pct.is_some_and(valid_boost_pct)
        {
            return Err(Error::bad(
                "Enter a profit boost percentage above 0% and up to 1,000%.",
            ));
        }
        if let Some(rules) = self.task.acca {
            if format != Format::Accumulator {
                return Err(Error::bad("Choose Acca to set accumulator requirements."));
            }
            rules.validate()?;
        }
        if self.task.plan.offer_id.is_some()
            && self
                .offer
                .as_ref()
                .is_none_or(|offer| !offer.confirmed || offer.book != self.task.book)
        {
            return Err(Error::bad(
                "Check the saved offer and its bookmaker before using this to-do.",
            ));
        }
        self.task.plan.validate_with(allowed)
    }

    /// Restrict unsupported offer markets while allowing explicit accumulator terms.
    pub fn can_match_football(&self) -> bool {
        let text = match &self.offer {
            Some(offer) => format!(
                "{} {} {} {}",
                self.task.title, self.task.note, offer.title, offer.terms
            ),
            None => format!("{} {}", self.task.title, self.task.note),
        }
        .to_lowercase()
        .replace('-', " ");
        let single_only = self.task.format == Format::Single
            && (!self.task.mixed_formats || self.offer.is_some());
        !text.split(|ch: char| !ch.is_alphanumeric()).any(|word| {
            word == "betbuilder"
                || (single_only
                    && matches!(word, "acca" | "accas" | "accumulator" | "accumulators"))
        }) && !["bet builder", "each way", "horse racing"]
            .iter()
            .any(|term| text.contains(term))
    }
}

/// Looks up a pending to-do by ID and loads any linked offer record.
pub fn find(db: &Connection, id: &str) -> Result<Details> {
    let task = store::get(db, "task", id)?.ok_or(Error(
        StatusCode::NOT_FOUND,
        "This to-do was already logged or removed.",
    ))?;
    Details::load(db, task)
}

/// HTTP handler for `GET /api/tasks`; lists pending to-dos for active bookmakers ordered by deadline, mode, and title.
pub async fn list(State(app): State<Shared>) -> Result<Json<Vec<Row<Details>>>> {
    let db = app.store.open()?;
    let gubbed = books::blocked_ids(&db)?;
    let mut tasks = store::list::<Task>(&db, "task")?
        .into_iter()
        .filter(|row| !gubbed.contains(&row.value.book))
        .map(|row| {
            Ok(Row {
                id: row.id,
                value: Details::load(&db, row.value)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    tasks.sort_by(|a, b| {
        let key = |row: &Row<Details>| {
            let mode_rank = match row.value.task.mode {
                Mode::Qualifying => 0u8,
                Mode::Freebet => 1u8,
                Mode::Boost => 2u8,
                Mode::Manual => 3u8,
            };
            (
                row.value.deadline().unwrap_or(NaiveDate::MAX),
                mode_rank,
                row.value.task.title.to_lowercase(),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(Json(tasks))
}

#[derive(Deserialize)]
pub struct Input {
    book: String,
    title: String,
    mode: Mode,
    stake: Option<f64>,
    format: Option<Format>,
    acca: Option<AccaRules>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    plan: Plan,
    #[serde(default)]
    offer_group: Option<String>,
    #[serde(default)]
    offer_label: Option<String>,
}

/// Validates and trims an optional offer group ID (1–64 printable ASCII characters without spaces).
pub(crate) fn normalise_offer_group(raw: Option<&str>) -> Result<Option<String>> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.len() > 64 || !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::bad(
            "Offer link ID must be 1–64 printable ASCII characters without spaces.",
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

/// Validates and trims an optional offer label (up to 200 bytes).
pub(crate) fn normalise_offer_label(raw: Option<&str>) -> Result<Option<String>> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.len() > 200 {
        return Err(Error::bad("Offer label must be 200 bytes or fewer."));
    }
    Ok(Some(trimmed.to_owned()))
}

/// HTTP handler for `POST /api/tasks`; creates a single pending to-do.
pub async fn add(
    State(app): State<Shared>,
    Json(input): Json<Input>,
) -> Result<(StatusCode, Json<Row<Task>>)> {
    let title = input.title.trim();
    if title.is_empty() || title.len() > 200 || input.note.len() > 4_000 {
        return Err(Error::bad(
            "Enter a title and keep the notes within 4,000 bytes.",
        ));
    }
    if input.stake.is_some_and(|stake| !valid_stake(stake)) {
        return Err(Error::bad("Enter a positive stake up to £10,000."));
    }
    let offer_group = normalise_offer_group(input.offer_group.as_deref())?;
    let offer_label = normalise_offer_label(input.offer_label.as_deref())?;
    let task = Task {
        book: input.book,
        title: title.into(),
        mode: input.mode,
        stake: input.stake,
        plan: input.plan,
        note: input.note,
        format: input.format.unwrap_or_else(|| Format::for_rules(input.acca)),
        acca: input.acca,
        mixed_formats: false,
        club_id: None,
        offer_group,
        offer_label,
    };
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    books::active(&tx, &task.book)?;
    let details = Details::load(&tx, task)?;
    details.require_format_in(&tx, details.task.format)?;
    let id = store::id();
    store::put(&tx, "task", &id, &details.task)?;
    tx.commit()?;
    Ok((
        StatusCode::CREATED,
        Json(Row {
            id,
            value: details.task,
        }),
    ))
}

#[derive(Deserialize)]
pub struct BatchInput {
    book: String,
    title: String,
    #[serde(default)]
    qualifying_count: u8,
    qualifying_stake: Option<f64>,
    qualifying_acca: Option<AccaRules>,
    #[serde(default)]
    free_count: u8,
    free_stake: Option<f64>,
    free_acca: Option<AccaRules>,
    #[serde(default)]
    boost_count: u8,
    boost_stake: Option<f64>,
    boost_pct: Option<f64>,
    boost_acca: Option<AccaRules>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    plan: Plan,
    #[serde(default)]
    offer_group: Option<String>,
    #[serde(default)]
    allow_negative_ev: bool,
}

pub(crate) fn batch_title(base: &str, mode: Mode, index: u8, mode_count: u8, total: u16) -> String {
    if total == 1 {
        return base.to_owned();
    }
    let kind = match mode {
        Mode::Qualifying => "Qualifying",
        Mode::Freebet => "Free bet",
        Mode::Boost => "Boosted bet",
        Mode::Manual => "Bet",
    };
    let suffix = if mode_count == 1 {
        format!(" — {kind}")
    } else {
        format!(" — {kind} {index}/{mode_count}")
    };
    let max_base = 200usize.saturating_sub(suffix.len());
    let mut end = base.len().min(max_base);
    while end > 0 && !base.is_char_boundary(end) {
        end -= 1;
    }
    let clipped = &base[..end];
    format!("{}{suffix}", clipped.trim_end())
}

/// HTTP handler for `POST /api/tasks/batch`; atomically creates up to 20 qualifying/free bet to-dos.
pub async fn add_batch(
    State(app): State<Shared>,
    Json(input): Json<BatchInput>,
) -> Result<(StatusCode, Json<Vec<Row<Task>>>)> {
    let title = input.title.trim();
    if title.is_empty() || title.len() > 200 || input.note.len() > 4_000 {
        return Err(Error::bad(
            "Enter a title and keep the notes within 4,000 bytes.",
        ));
    }
    let total = u16::from(input.qualifying_count)
        + u16::from(input.free_count)
        + u16::from(input.boost_count);
    if total == 0 {
        return Err(Error::bad(
            "Choose at least 1 qualifying, free, or boosted bet.",
        ));
    }
    if total > 20 {
        return Err(Error::bad("Add up to 20 to-dos at once."));
    }
    if input.qualifying_count > 0 && input.qualifying_stake.is_some_and(|stake| !valid_stake(stake)) {
        return Err(Error::bad("Enter a positive qualifying stake up to £10,000."));
    }
    if input.free_count > 0 && input.free_stake.is_some_and(|stake| !valid_stake(stake)) {
        return Err(Error::bad("Enter a positive free bet stake up to £10,000."));
    }
    if input.boost_count > 0 && input.boost_stake.is_some_and(|stake| !valid_stake(stake)) {
        return Err(Error::bad("Enter a positive boosted bet stake up to £10,000."));
    }
    let resolved_boost_pct = input.boost_pct.or(input.plan.boost_pct);
    if input.boost_count > 0 && !resolved_boost_pct.is_some_and(valid_boost_pct) {
        return Err(Error::bad(
            "Enter a profit boost percentage above 0% and up to 1,000%.",
        ));
    }

    let offer_group = match normalise_offer_group(input.offer_group.as_deref())? {
        Some(custom) => Some(custom),
        None if total > 1 => Some(store::id()),
        None => None,
    };
    let offer_label = offer_group.as_ref().map(|_| title.to_owned());

    let has_single = (input.qualifying_count > 0 && input.qualifying_acca.is_none())
        || (input.free_count > 0 && input.free_acca.is_none())
        || (input.boost_count > 0 && input.boost_acca.is_none());
    let has_acca = (input.qualifying_count > 0 && input.qualifying_acca.is_some())
        || (input.free_count > 0 && input.free_acca.is_some())
        || (input.boost_count > 0 && input.boost_acca.is_some());
    let mixed_formats = has_single && has_acca;
    let mut planned = Vec::with_capacity(usize::from(total));
    for i in 1..=input.qualifying_count {
        let mut plan = input.plan.clone();
        plan.free_stake_returned = false;
        plan.boost_pct = None;
        planned.push(Task {
            book: input.book.clone(),
            title: batch_title(title, Mode::Qualifying, i, input.qualifying_count, total),
            mode: Mode::Qualifying,
            stake: input.qualifying_stake,
            plan,
            note: input.note.clone(),
            format: Format::for_rules(input.qualifying_acca),
            acca: input.qualifying_acca,
            mixed_formats,
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        });
    }
    for i in 1..=input.free_count {
        let mut plan = input.plan.clone();
        plan.boost_pct = None;
        planned.push(Task {
            book: input.book.clone(),
            title: batch_title(title, Mode::Freebet, i, input.free_count, total),
            mode: Mode::Freebet,
            stake: input.free_stake,
            plan,
            note: input.note.clone(),
            format: Format::for_rules(input.free_acca),
            acca: input.free_acca,
            mixed_formats,
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        });
    }
    for i in 1..=input.boost_count {
        let mut plan = input.plan.clone();
        plan.free_stake_returned = false;
        plan.boost_pct = resolved_boost_pct;
        planned.push(Task {
            book: input.book.clone(),
            title: batch_title(title, Mode::Boost, i, input.boost_count, total),
            mode: Mode::Boost,
            stake: input.boost_stake,
            plan,
            note: input.note.clone(),
            format: Format::for_rules(input.boost_acca),
            acca: input.boost_acca,
            mixed_formats,
            club_id: None,
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        });
    }

    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    books::active(&tx, &input.book)?;
    if !input.allow_negative_ev && input.qualifying_count > 0 && input.free_count > 0 {
        let rates = crate::ev::HistoricalRates::load(&tx)?;
        let ev = crate::ev::evaluate_batch(
            &rates,
            input.qualifying_count,
            input.qualifying_stake,
            Format::for_rules(input.qualifying_acca),
            input.free_count,
            input.free_stake,
            Format::for_rules(input.free_acca),
            input.plan.free_stake_returned,
        );
        if ev.evaluable && !ev.profitable {
            return Err(Error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "This offer has negative expected value based on your historical qualifying loss and free-bet rates, so it was not added.",
            ));
        }
    }
    let mut created = Vec::with_capacity(planned.len());
    for task in planned {
        let details = Details::load(&tx, task)?;
        details.require_format_in(&tx, details.task.format)?;
        let id = store::id();
        store::put(&tx, "task", &id, &details.task)?;
        created.push(Row {
            id,
            value: details.task,
        });
    }
    tx.commit()?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[derive(Deserialize)]
pub struct LinkOfferInput {
    #[serde(default)]
    pub offer_group: Option<String>,
    #[serde(default)]
    pub offer_label: Option<String>,
}

/// HTTP handler for `PUT /api/tasks/{id}/offer`; links or unlinks a pending to-do to an offer group.
pub async fn link_offer(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<LinkOfferInput>,
) -> Result<Json<Row<Task>>> {
    let offer_group = normalise_offer_group(input.offer_group.as_deref())?;
    let offer_label = normalise_offer_label(input.offer_label.as_deref())?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut task: Task = store::get(&tx, "task", &id)?.ok_or(Error(
        StatusCode::NOT_FOUND,
        "This to-do was already logged or removed.",
    ))?;
    task.offer_group = offer_group;
    task.offer_label = if task.offer_group.is_some() {
        offer_label.or(task.offer_label)
    } else {
        None
    };
    store::put(&tx, "task", &id, &task)?;
    tx.commit()?;
    Ok(Json(Row { id, value: task }))
}

#[derive(Deserialize)]
pub struct UpdateStakeInput {
    #[serde(default)]
    pub stake: Option<f64>,
}

/// HTTP handler for `PUT /api/tasks/{id}/stake` and `PUT /api/v1/todos/{id}/stake`;
/// updates or clears the planned stake on a pending to-do atomically.
pub async fn update_stake(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<UpdateStakeInput>,
) -> Result<Json<Row<Task>>> {
    let stake = match input.stake {
        Some(value) => {
            if !valid_stake(value) {
                return Err(Error::bad("Enter a positive stake up to £10,000."));
            }
            let rounded_pence = pence(value);
            if rounded_pence <= 0 {
                return Err(Error::bad("Enter a positive stake up to £10,000."));
            }
            Some(rounded_pence as f64 / 100.0)
        }
        None => None,
    };
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut task: Task = store::get(&tx, "task", &id)?.ok_or(Error(
        StatusCode::NOT_FOUND,
        "This to-do was already logged or removed.",
    ))?;
    task.stake = stake;
    store::put(&tx, "task", &id, &task)?;
    tx.commit()?;
    Ok(Json(Row { id, value: task }))
}

/// HTTP handler for `DELETE /api/tasks/{id}`; deletes a pending to-do.
pub async fn remove(State(app): State<Shared>, Path(id): Path<String>) -> Result<StatusCode> {
    store::remove(&app.store.open()?, "task", &id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_details(title: &str, note: &str, offer: Option<Offer>) -> Details {
        Details {
            task: Task {
                book: "coral".into(),
                title: title.into(),
                mode: Mode::Qualifying,
                stake: Some(10.0),
                format: Format::Single,
                acca: None,
                mixed_formats: false,
                note: note.into(),
                plan: Plan {
                    due: NaiveDate::from_ymd_opt(2026, 12, 20),
                    offer_id: offer.as_ref().map(|_| "offer-1".into()),
                    ..Plan::default()
                },
                club_id: None,
                offer_group: None,
                offer_label: None,
            },
            offer,
        }
    }

    #[test]
    fn picks_earliest_of_task_due_and_offer_expiry() {
        let offer = Offer {
            book: "coral".into(),
            title: "Free bet".into(),
            terms: "Min odds 2.0".into(),
            expiry: NaiveDate::from_ymd_opt(2026, 12, 15),
            confirmed: true,
        };
        let details = sample_details("Qualifying bet", "", Some(offer));
        assert_eq!(details.deadline(), NaiveDate::from_ymd_opt(2026, 12, 15));
    }

    #[test]
    fn detects_non_football_single_offer_terms() {
        assert!(sample_details("Bet 10 get 10", "Premier League single", None).can_match_football());
        assert!(!sample_details("Weekend acca", "", None).can_match_football());
        assert!(!sample_details("Offer", "Use a Bet-Builder on football", None).can_match_football());
        assert!(!sample_details("Cheltenham", "Horse racing each-way", None).can_match_football());
    }

    #[test]
    fn accumulator_format_allows_acca_terms_but_not_bet_builders() {
        let mut details = sample_details("Weekend acca", "Accumulator", None);
        assert!(!details.can_match_football());
        details.task.mixed_formats = true;
        assert!(details.can_match_football());
        details.task.mixed_formats = false;
        details.task.format = Format::Accumulator;
        assert!(details.can_match_football());
        details.task.note = "Bet-builder required".into();
        assert!(!details.can_match_football());
    }

    #[test]
    fn requires_single_format_and_confirmed_matching_offer() {
        let mut details = sample_details(
            "Offer",
            "",
            Some(Offer {
                book: "coral".into(),
                title: "Welcome".into(),
                terms: "".into(),
                expiry: None,
                confirmed: true,
            }),
        );
        assert!(details.require_single().is_ok());

        details.offer.as_mut().unwrap().confirmed = false;
        assert!(details.require_single().is_err());

        details.offer.as_mut().unwrap().confirmed = true;
        details.offer.as_mut().unwrap().book = "other".into();
        assert!(details.require_single().is_err());

        details.offer = None;
        details.task.plan.offer_id = None;
        details.task.format = Format::Accumulator;
        assert!(details.require_single().is_err());
    }

    #[test]
    fn formats_single_and_multi_bet_batch_titles() {
        assert_eq!(batch_title("Sky Club", Mode::Qualifying, 1, 1, 1), "Sky Club");
        assert_eq!(
            batch_title("Sky Club", Mode::Qualifying, 1, 1, 4),
            "Sky Club — Qualifying"
        );
        assert_eq!(
            batch_title("Sky Club", Mode::Freebet, 2, 3, 4),
            "Sky Club — Free bet 2/3"
        );
    }
}
