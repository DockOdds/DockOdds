//! ============================================================================
//! Module:      crate::clubs
//! Purpose:     Weekly bet clubs, this-week progress tracking, and Monday 01:00 scheduler.
//! Details:     Stores recurring weekly bet club templates, calculates Mon–Sun
//!              UK progress from open to-dos and logged bets, and queues weekly
//!              to-dos idempotently every Monday at 01:00 Europe/London.
//! ============================================================================

use std::{collections::HashMap, time::Duration};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveTime, TimeZone, Timelike, Utc, Weekday};
use chrono_tz::Europe::London;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{
    books,
    calculator::Mode,
    football,
    ledger::Bet,
    server::{Error, Result, Shared},
    settings::valid_stake,
    store::{self, Row, Store},
    tasks::{self, Format, Plan, Task},
};

/// Maximum UTF-8 byte length for a bet club title.
const MAX_TITLE_BYTES: usize = 200;
/// Maximum UTF-8 byte length for bet club notes.
const MAX_NOTE_BYTES: usize = 4_000;
/// Maximum qualifying or free bets allowed per club side.
const MAX_BETS_PER_SIDE: u8 = 10;
/// Maximum combined weekly bets per club.
const MAX_TOTAL_BETS: u16 = 20;
/// Local UK hour (01:00) on Monday when weekly bet clubs are queued into To-dos.
const MONDAY_RELEASE_HOUR: u32 = 1;
/// Upper bound on scheduler sleep so host sleep/wake cycles recover quickly.
const MAX_SCHEDULER_SLEEP: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Club {
    pub book: String,
    pub title: String,
    #[serde(default)]
    pub qualifying: u8,
    #[serde(default)]
    pub free: u8,
    #[serde(default)]
    pub qualifying_stake: Option<f64>,
    #[serde(default)]
    pub free_stake: Option<f64>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub plan: Plan,
}

#[derive(Debug, Deserialize)]
pub struct Input {
    pub book: String,
    pub title: String,
    #[serde(default)]
    pub qualifying: u8,
    #[serde(default)]
    pub qualifying_stake: Option<f64>,
    #[serde(default)]
    pub free: u8,
    #[serde(default)]
    pub free_stake: Option<f64>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub plan: Plan,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClubProgress {
    pub id: String,
    pub value: Club,
    pub queued_this_week: bool,
    pub open_qualifying: u16,
    pub open_free: u16,
    pub done_qualifying: u16,
    pub done_free: u16,
}

#[derive(Debug, Serialize)]
pub struct ClubsReport {
    pub week_start: NaiveDate,
    pub week_end: NaiveDate,
    pub next_run_at: DateTime<Utc>,
    pub clubs: Vec<ClubProgress>,
}

#[derive(Debug, Serialize)]
pub struct RunResult {
    pub added: usize,
    pub already_queued: bool,
}

#[derive(Default)]
struct WeeklyCounts {
    open_qualifying: u16,
    open_free: u16,
    done_qualifying: u16,
    done_free: u16,
}

/// Returns the inclusive `(Monday, Sunday)` UK calendar bounds for the week containing `now`.
pub fn uk_week_bounds(now: DateTime<Utc>) -> (NaiveDate, NaiveDate) {
    let today = now.with_timezone(&London).date_naive();
    let offset = u64::from(today.weekday().num_days_from_monday());
    let monday = today.checked_sub_days(Days::new(offset)).unwrap_or(today);
    let sunday = monday.checked_add_days(Days::new(6)).unwrap_or(monday);
    (monday, sunday)
}

/// Returns `true` once Monday 01:00 `Europe/London` has been reached for the current UK week.
pub fn monday_release_passed(now: DateTime<Utc>) -> bool {
    let local = now.with_timezone(&London);
    local.weekday() != Weekday::Mon || local.hour() >= MONDAY_RELEASE_HOUR
}

/// Computes the next Monday 01:00 `Europe/London` instant strictly after `now`.
pub fn next_monday_1am_utc(now: DateTime<Utc>) -> DateTime<Utc> {
    let local = now.with_timezone(&London);
    let (monday, _) = uk_week_bounds(now);
    let target_date = if local.weekday() == Weekday::Mon && local.hour() < MONDAY_RELEASE_HOUR {
        local.date_naive()
    } else {
        monday.checked_add_days(Days::new(7)).unwrap_or(monday)
    };
    let time = NaiveTime::from_hms_opt(MONDAY_RELEASE_HOUR, 0, 0).unwrap_or(NaiveTime::MIN);
    let naive = target_date.and_time(time);
    let resolved = London
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| London.from_local_datetime(&naive).latest());
    match resolved {
        Some(dt) => dt.with_timezone(&Utc),
        None => now + chrono::Duration::hours(1),
    }
}

/// Computes the bounded sleep duration before the scheduler checks again.
pub fn duration_until_next_check(now: DateTime<Utc>) -> Duration {
    let next = next_monday_1am_utc(now);
    let delta = next.signed_duration_since(now);
    let until = delta.to_std().unwrap_or(Duration::from_secs(1));
    until.clamp(Duration::from_secs(1), MAX_SCHEDULER_SLEEP)
}

fn run_key(club_id: &str, week_start: NaiveDate) -> String {
    format!("{club_id}/{}", week_start.format("%Y-%m-%d"))
}

fn validate_club(db: &Connection, input: Input) -> Result<Club> {
    let title = input.title.trim();
    if title.is_empty() || title.len() > MAX_TITLE_BYTES || input.note.len() > MAX_NOTE_BYTES {
        return Err(Error::bad(
            "Enter a title and keep the notes within 4,000 bytes.",
        ));
    }
    if input.qualifying > MAX_BETS_PER_SIDE || input.free > MAX_BETS_PER_SIDE {
        return Err(Error::bad(
            "Choose up to 10 qualifying bets and 10 free bets per week.",
        ));
    }
    let total = u16::from(input.qualifying) + u16::from(input.free);
    if total == 0 {
        return Err(Error::bad(
            "Choose at least 1 qualifying bet or free bet.",
        ));
    }
    if total > MAX_TOTAL_BETS {
        return Err(Error::bad("Add up to 20 weekly bets per club."));
    }
    if input.qualifying > 0
        && input
            .qualifying_stake
            .is_some_and(|stake| !valid_stake(stake))
    {
        return Err(Error::bad(
            "Enter a positive qualifying stake up to £10,000.",
        ));
    }
    if input.free > 0 && input.free_stake.is_some_and(|stake| !valid_stake(stake)) {
        return Err(Error::bad(
            "Enter a positive free bet stake up to £10,000.",
        ));
    }
    books::active(db, &input.book)?;
    let mut plan = input.plan;
    plan.due = None;
    plan.offer_id = None;
    if input.free == 0 {
        plan.free_stake_returned = false;
    }
    plan.validate_with(|id| football::find_league(db, id).ok().flatten().is_some())?;
    Ok(Club {
        book: input.book,
        title: title.into(),
        qualifying: input.qualifying,
        free: input.free,
        qualifying_stake: (input.qualifying > 0)
            .then_some(input.qualifying_stake)
            .flatten(),
        free_stake: (input.free > 0).then_some(input.free_stake).flatten(),
        note: input.note,
        plan,
    })
}

fn build_club_tasks(
    club_id: &str,
    club: &Club,
    week_start: NaiveDate,
    week_end: NaiveDate,
) -> Vec<Task> {
    let total = u16::from(club.qualifying) + u16::from(club.free);
    let offer_group = Some(format!("club-{club_id}-{week_start}"));
    let offer_label = Some(format!("{} (wk {})", club.title, week_start));
    let mut planned = Vec::with_capacity(usize::from(total));
    for i in 1..=club.qualifying {
        let mut plan = club.plan.clone();
        plan.due = Some(week_end);
        plan.offer_id = None;
        plan.free_stake_returned = false;
        planned.push(Task {
            book: club.book.clone(),
            title: tasks::batch_title(&club.title, Mode::Qualifying, i, club.qualifying, total),
            mode: Mode::Qualifying,
            stake: club.qualifying_stake,
            format: Format::Single,
            acca: None,
            mixed_formats: false,
            note: club.note.clone(),
            plan,
            club_id: Some(club_id.to_owned()),
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        });
    }
    for i in 1..=club.free {
        let mut plan = club.plan.clone();
        plan.due = Some(week_end);
        plan.offer_id = None;
        planned.push(Task {
            book: club.book.clone(),
            title: tasks::batch_title(&club.title, Mode::Freebet, i, club.free, total),
            mode: Mode::Freebet,
            stake: club.free_stake,
            format: Format::Single,
            acca: None,
            mixed_formats: false,
            note: club.note.clone(),
            plan,
            club_id: Some(club_id.to_owned()),
            offer_group: offer_group.clone(),
            offer_label: offer_label.clone(),
        });
    }
    planned
}

fn queue_club_in_tx(
    tx: &Connection,
    club_id: &str,
    club: &Club,
    week_start: NaiveDate,
    week_end: NaiveDate,
) -> Result<(usize, bool)> {
    let key = run_key(club_id, week_start);
    if store::get::<bool>(tx, "club-run", &key)?.unwrap_or(false) {
        return Ok((0, true));
    }
    let planned = build_club_tasks(club_id, club, week_start, week_end);
    for task in &planned {
        let id = store::id();
        store::put(tx, "task", &id, task)?;
    }
    store::put(tx, "club-run", &key, &true)?;
    Ok((planned.len(), false))
}

/// Queues weekly to-dos for every active bet club whose Monday 01:00 UK run has not occurred yet.
///
/// Parameters:
/// - `store`: Application SQLite store.
/// - `now`: Current UTC timestamp.
///
/// Returns:
/// - Total number of to-do tasks created across all clubs during this run.
pub fn queue_due_clubs(store: &Store, now: DateTime<Utc>) -> Result<usize> {
    if !monday_release_passed(now) {
        return Ok(0);
    }
    let (week_start, week_end) = uk_week_bounds(now);
    let mut db = store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let clubs = store::list::<Club>(&tx, "club")?;
    let mut added = 0usize;
    for row in clubs {
        if books::active(&tx, &row.value.book).is_err() {
            continue;
        }
        let (count, _) = queue_club_in_tx(&tx, &row.id, &row.value, week_start, week_end)?;
        added = added.saturating_add(count);
    }
    tx.commit()?;
    Ok(added)
}

/// Spawns the background scheduler that queues weekly bet clubs at Monday 01:00 `Europe/London`.
pub fn spawn_weekly_task(app: Shared) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let task_app = app.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = queue_due_clubs(&task_app.store, Utc::now());
            })
            .await;

            let sleep_for = duration_until_next_check(Utc::now());
            tokio::time::sleep(sleep_for).await;
        }
    })
}

/// Builds the weekly bet clubs report for `now` (current UK Mon–Sun week).
pub fn report_at(db: &Connection, now: DateTime<Utc>) -> Result<ClubsReport> {
    let (week_start, week_end) = uk_week_bounds(now);
    let gubbed = books::blocked_ids(db)?;
    let mut clubs: Vec<Row<Club>> = store::list::<Club>(db, "club")?
        .into_iter()
        .filter(|row| !gubbed.contains(&row.value.book))
        .collect();
    clubs.sort_by_key(|a| a.value.title.to_lowercase());

    let mut counts: HashMap<String, WeeklyCounts> = HashMap::new();
    for row in store::list::<Task>(db, "task")? {
        if let Some(club_id) = row.value.club_id {
            let entry = counts.entry(club_id).or_default();
            match row.value.mode {
                Mode::Qualifying => entry.open_qualifying = entry.open_qualifying.saturating_add(1),
                Mode::Freebet => entry.open_free = entry.open_free.saturating_add(1),
                Mode::Boost | Mode::Manual => {}
            }
        }
    }

    for row in store::list::<Bet>(db, "bet")? {
        if row.value.archived {
            continue;
        }
        let Some(club_id) = row.value.club_id else {
            continue;
        };
        let bet_date = row.value.logged_at.with_timezone(&London).date_naive();
        if bet_date < week_start || bet_date > week_end {
            continue;
        }
        let entry = counts.entry(club_id).or_default();
        match row.value.mode {
            Mode::Qualifying => entry.done_qualifying = entry.done_qualifying.saturating_add(1),
            Mode::Freebet => entry.done_free = entry.done_free.saturating_add(1),
            Mode::Boost | Mode::Manual => {}
        }
    }

    let mut items = Vec::with_capacity(clubs.len());
    for row in clubs {
        let queued = store::get::<bool>(db, "club-run", &run_key(&row.id, week_start))?
            .unwrap_or(false);
        let tally = counts.remove(&row.id).unwrap_or_default();
        items.push(ClubProgress {
            id: row.id,
            value: row.value,
            queued_this_week: queued,
            open_qualifying: tally.open_qualifying,
            open_free: tally.open_free,
            done_qualifying: tally.done_qualifying,
            done_free: tally.done_free,
        });
    }

    Ok(ClubsReport {
        week_start,
        week_end,
        next_run_at: next_monday_1am_utc(now),
        clubs: items,
    })
}

/// HTTP handler for `GET /api/clubs`; lists weekly bet clubs and this week's progress.
pub async fn list(State(app): State<Shared>) -> Result<Json<ClubsReport>> {
    let db = app.store.open()?;
    Ok(Json(report_at(&db, Utc::now())?))
}

/// HTTP handler for `POST /api/clubs`; creates a recurring weekly bet club.
pub async fn add(
    State(app): State<Shared>,
    Json(input): Json<Input>,
) -> Result<(StatusCode, Json<Row<Club>>)> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let club = validate_club(&tx, input)?;
    let id = store::id();
    store::put(&tx, "club", &id, &club)?;
    tx.commit()?;
    Ok((StatusCode::CREATED, Json(Row { id, value: club })))
}

/// HTTP handler for `POST /api/clubs/{id}/run`; queues this week's to-dos for one club if not yet queued.
pub async fn run_now(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> Result<Json<RunResult>> {
    let (week_start, week_end) = uk_week_bounds(Utc::now());
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let club: Club = store::get(&tx, "club", &id)?.ok_or(Error(
        StatusCode::NOT_FOUND,
        "That bet club was already removed.",
    ))?;
    books::active(&tx, &club.book)?;
    let (added, already_queued) = queue_club_in_tx(&tx, &id, &club, week_start, week_end)?;
    tx.commit()?;
    Ok(Json(RunResult {
        added,
        already_queued,
    }))
}

/// HTTP handler for `DELETE /api/clubs/{id}`; removes a weekly bet club template.
pub async fn remove(State(app): State<Shared>, Path(id): Path<String>) -> Result<StatusCode> {
    store::remove(&app.store.open()?, "club", &id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn seed_book(store: &Store, id: &str, status: &str) {
        let db = store.open().unwrap();
        store::put(
            &db,
            "book",
            id,
            &json!({ "name": id, "feed": id, "status": status }),
        )
        .unwrap();
    }

    #[test]
    fn deserializes_legacy_club_records() {
        let legacy: Club = serde_json::from_value(json!({
            "book": "skybet",
            "title": "Sky Bet",
            "qualifying": 1,
            "free": 2,
            "qualifying_stake": 30.0,
            "free_stake": 2.5,
            "note": "",
            "plan": {
                "league": null,
                "due": null,
                "offer_id": null,
                "filters": {
                    "min_back": null,
                    "max_back": null,
                    "max_liability": null,
                    "min_liquidity": null
                },
                "free_stake_returned": false
            }
        }))
        .unwrap();
        assert_eq!(legacy.book, "skybet");
        assert_eq!(legacy.qualifying, 1);
        assert_eq!(legacy.free, 2);
        assert_eq!(legacy.qualifying_stake, Some(30.0));
        assert_eq!(legacy.free_stake, Some(2.5));
    }

    #[test]
    fn computes_monday_1am_uk_schedule_across_winter_and_bst() {
        // Sunday 2026-12-13 23:30 UTC (GMT) -> Monday 2026-12-14 01:00 UTC
        let sun_winter = Utc.with_ymd_and_hms(2026, 12, 13, 23, 30, 0).unwrap();
        assert!(monday_release_passed(sun_winter));
        assert_eq!(
            next_monday_1am_utc(sun_winter),
            Utc.with_ymd_and_hms(2026, 12, 14, 1, 0, 0).unwrap()
        );

        // Monday 2026-12-14 00:30 UTC (GMT) -> not released yet, next run 01:00 UTC same day
        let mon_early = Utc.with_ymd_and_hms(2026, 12, 14, 0, 30, 0).unwrap();
        assert!(!monday_release_passed(mon_early));
        assert_eq!(
            next_monday_1am_utc(mon_early),
            Utc.with_ymd_and_hms(2026, 12, 14, 1, 0, 0).unwrap()
        );

        // Monday 2026-12-14 01:00 UTC (GMT) -> released, next run is 2026-12-21 01:00 UTC
        let mon_exact = Utc.with_ymd_and_hms(2026, 12, 14, 1, 0, 0).unwrap();
        assert!(monday_release_passed(mon_exact));
        assert_eq!(
            next_monday_1am_utc(mon_exact),
            Utc.with_ymd_and_hms(2026, 12, 21, 1, 0, 0).unwrap()
        );

        // BST: Sunday 2026-07-05 22:00 UTC (23:00 BST) -> Monday 2026-07-06 01:00 BST = 00:00 UTC
        let sun_summer = Utc.with_ymd_and_hms(2026, 7, 5, 22, 0, 0).unwrap();
        assert_eq!(
            next_monday_1am_utc(sun_summer),
            Utc.with_ymd_and_hms(2026, 7, 6, 0, 0, 0).unwrap()
        );
    }

    #[test]
    fn queues_due_clubs_once_per_week_and_tracks_progress() {
        let dir = std::env::temp_dir().join(format!("dockodds-clubs-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        seed_book(&store, "skybet", "known");
        seed_book(&store, "gubbedbook", "blocked");

        {
            let db = store.open().unwrap();
            store::put(
                &db,
                "club",
                "club-sky",
                &Club {
                    book: "skybet".into(),
                    title: "Sky Bet Club".into(),
                    qualifying: 2,
                    free: 1,
                    qualifying_stake: Some(15.0),
                    free_stake: Some(5.0),
                    note: "Min odds 2.0".into(),
                    plan: Plan::default(),
                },
            )
            .unwrap();
            store::put(
                &db,
                "club",
                "club-gubbed",
                &Club {
                    book: "gubbedbook".into(),
                    title: "Blocked Club".into(),
                    qualifying: 1,
                    free: 1,
                    qualifying_stake: Some(10.0),
                    free_stake: Some(5.0),
                    note: String::new(),
                    plan: Plan::default(),
                },
            )
            .unwrap();
        }

        // Before Monday 01:00 UK -> nothing queued
        let mon_0030 = Utc.with_ymd_and_hms(2026, 12, 14, 0, 30, 0).unwrap();
        assert_eq!(queue_due_clubs(&store, mon_0030).unwrap(), 0);

        // At Monday 01:00 UK -> queues 3 tasks for active club, skips blocked bookie
        let mon_0100 = Utc.with_ymd_and_hms(2026, 12, 14, 1, 0, 0).unwrap();
        assert_eq!(queue_due_clubs(&store, mon_0100).unwrap(), 3);
        // Second run same week is idempotent
        assert_eq!(queue_due_clubs(&store, mon_0100).unwrap(), 0);

        let db = store.open().unwrap();
        let report = report_at(&db, mon_0100).unwrap();
        assert_eq!(report.week_start, NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        assert_eq!(report.week_end, NaiveDate::from_ymd_opt(2026, 12, 20).unwrap());

        let sky = report.clubs.iter().find(|c| c.id == "club-sky").unwrap();
        assert!(sky.queued_this_week);
        assert_eq!(sky.open_qualifying, 2);
        assert_eq!(sky.open_free, 1);
        assert_eq!(sky.done_qualifying, 0);
        assert_eq!(sky.done_free, 0);

        // Next Monday 01:00 UK -> queues a fresh batch for the new week
        let next_mon = Utc.with_ymd_and_hms(2026, 12, 21, 1, 0, 0).unwrap();
        assert_eq!(queue_due_clubs(&store, next_mon).unwrap(), 3);

        let _ = std::fs::remove_dir_all(dir);
    }
}
