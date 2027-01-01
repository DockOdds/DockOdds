//! ============================================================================
//! Module:      crate::ledger::review
//! Purpose:     Bet settlement, venue withdrawal tracking, and P&L reporting.
//! Details:     Aggregates realised settlements, open bet estimates, compacted
//!              historical roll-ups, 6-month P&L bars, and pending withdrawals
//!              in signed integer pence.
//! ============================================================================

use std::collections::{BTreeMap, HashSet};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Utc};
use chrono_tz::Europe::London;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{
    calculator::{Mode, ProfitStrategy, calculate, pence},
    maintenance,
    server::{Error, Result, Shared},
    store::{self, Row, Store},
    tasks::{self, LinkOfferInput, Task},
};

use super::Bet;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Settlement {
    pub(crate) net_pence: i64,
    pub(crate) date: NaiveDate,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) withdrawals: Vec<Withdrawal>,
}

impl Settlement {
    pub(crate) fn auto(net_pence: i64, date: NaiveDate) -> Self {
        Self {
            net_pence,
            date,
            withdrawals: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Venue {
    Bookmaker,
    Exchange,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Withdrawal {
    pub(crate) venue: Venue,
    pub(crate) amount_pence: i64,
    pub(crate) withdrawn_at: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
pub struct Settle {
    net: f64,
    bookmaker_withdrawal: Option<f64>,
    exchange_withdrawal: Option<f64>,
}

/// HTTP handler for `PUT /api/bets/{id}/settlement`; records final P&L and pending withdrawals.
pub async fn settle(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<Settle>,
) -> Result<StatusCode> {
    let net = net_amount(input.net)?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut bet = find(&tx, &id)?;
    let withdrawals = planned_withdrawals(&bet, &input)?;
    if let Some(previous) = &bet.settlement {
        if previous.net_pence == net && same_plan(&previous.withdrawals, &withdrawals) {
            return Ok(StatusCode::NO_CONTENT);
        }
        return Err(Error(StatusCode::CONFLICT, "This bet is already settled."));
    }
    bet.settlement = Some(Settlement {
        net_pence: net,
        date: Utc::now().with_timezone(&London).date_naive(),
        withdrawals,
    });
    store::put(&tx, "bet", &id, &bet)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

fn planned_withdrawals(bet: &Bet, input: &Settle) -> Result<Vec<Withdrawal>> {
    [
        (Venue::Bookmaker, input.bookmaker_withdrawal),
        (Venue::Exchange, input.exchange_withdrawal),
    ]
    .into_iter()
    .filter_map(|(venue, amount)| {
        amount
            .filter(|amount| *amount != 0.0)
            .map(|amount| (venue, amount))
    })
    .map(|(venue, amount)| {
        if !(0.01..=10_000_000.0).contains(&amount) || account(bet, venue).is_none() {
            return Err(Error::bad(
                "Enter a positive amount for each withdrawal and choose a recorded venue.",
            ));
        }
        Ok(Withdrawal {
            venue,
            amount_pence: pence(amount),
            withdrawn_at: None,
        })
    })
    .collect()
}

fn account(bet: &Bet, venue: Venue) -> Option<&str> {
    let id = match venue {
        Venue::Bookmaker => Some(bet.book.as_str()),
        Venue::Exchange => bet.exchange.as_deref(),
    };
    id.filter(|id| !id.trim().is_empty())
}

fn net_amount(net: f64) -> Result<i64> {
    if !(-10_000_000.0..=10_000_000.0).contains(&net) {
        return Err(Error::bad(
            "Enter the actual net profit or loss for both bets combined.",
        ));
    }
    Ok(pence(net))
}

fn same_plan(a: &[Withdrawal], b: &[Withdrawal]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.venue == b.venue && a.amount_pence == b.amount_pence)
}

pub async fn withdraw(
    State(app): State<Shared>,
    Path((id, venue)): Path<(String, Venue)>,
) -> Result<StatusCode> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut bet = find(&tx, &id)?;
    let entry = bet
        .settlement
        .as_mut()
        .and_then(|settled| {
            settled
                .withdrawals
                .iter_mut()
                .find(|entry| entry.venue == venue)
        })
        .ok_or(Error(
            StatusCode::NOT_FOUND,
            "This withdrawal is not in the bet log.",
        ))?;
    if entry.withdrawn_at.is_none() {
        entry.withdrawn_at = Some(Utc::now());
        store::put(&tx, "bet", &id, &bet)?;
    }
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `PUT /api/bets/{id}/offer`; links or unlinks a logged bet to an offer group.
pub async fn link_offer(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<LinkOfferInput>,
) -> Result<StatusCode> {
    let offer_group = tasks::normalise_offer_group(input.offer_group.as_deref())?;
    let offer_label = tasks::normalise_offer_label(input.offer_label.as_deref())?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut bet = find(&tx, &id)?;
    bet.offer_group = offer_group;
    bet.offer_label = if bet.offer_group.is_some() {
        offer_label.or(bet.offer_label)
    } else {
        None
    };
    store::put(&tx, "bet", &id, &bet)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

fn find(db: &Connection, id: &str) -> Result<Bet> {
    let bet: Bet =
        store::get(db, "bet", id)?.ok_or(Error(StatusCode::NOT_FOUND, "Bet not found."))?;
    if bet.archived || bet.mode == Mode::Manual {
        return Err(Error::bad("Choose an active matched bet."));
    }
    Ok(bet)
}

#[derive(Deserialize, Default, Serialize)]
#[serde(default)]
pub(crate) struct Rollup {
    pub(crate) net_pence: i64,
    pub(crate) count: usize,
}

#[derive(Deserialize, Default, Serialize)]
#[serde(default)]
pub(crate) struct CompactHistory {
    pub(crate) native: Rollup,
    pub(crate) legacy: Rollup,
}

pub fn compact_settled_before(db: &Connection, cutoff: NaiveDate) -> Result<usize> {
    let mut history =
        store::get::<CompactHistory>(db, "ledger", "compacted")?.unwrap_or_default();
    let mut compacted = 0usize;

    for row in store::list::<Bet>(db, "bet")? {
        if row.value.archived {
            continue;
        }
        let candidate = if let Some(settled) = &row.value.settlement {
            let all_withdrawn = settled
                .withdrawals
                .iter()
                .all(|entry| entry.withdrawn_at.is_some());
            (all_withdrawn && settled.date < cutoff).then_some(settled.net_pence)
        } else if row.value.mode == Mode::Manual {
            let day = row.value.logged_at.with_timezone(&London).date_naive();
            (day < cutoff).then_some(row.value.expected_pence.unwrap_or(0))
        } else {
            None
        };

        let Some(net_pence) = candidate else {
            continue;
        };
        history.native.net_pence = history.native.net_pence.saturating_add(net_pence);
        history.native.count = history.native.count.saturating_add(1);
        store::insert_compacted_bet(db, &row.id)?;
        store::remove(db, "bet", &row.id)?;
        compacted += 1;
    }

    if compacted > 0 {
        store::put(db, "ledger", "compacted", &history)?;
    }
    Ok(compacted)
}

#[derive(Serialize)]
struct WithdrawalRow {
    bet_id: String,
    event: String,
    account: String,
    date: NaiveDate,
    #[serde(flatten)]
    withdrawal: Withdrawal,
}

#[derive(Serialize)]
struct Month {
    start: NaiveDate,
    net_pence: i64,
    entries: usize,
}

#[derive(Serialize)]
struct ManualEntry {
    event: String,
    book: String,
    logged_at: DateTime<Utc>,
    realised: bool,
    amount_pence: Option<i64>,
}

#[derive(Serialize, Default)]
struct ManualSummary {
    realised_pence: i64,
    open_expected_pence: i64,
    recent: Vec<ManualEntry>,
}

#[derive(Serialize, Default)]
struct ActivitySummary {
    this_week: usize,
    last_7_days: usize,
    last_30_days: usize,
    active_days_30d: usize,
    bets_per_week: f64,
    last_logged_at: Option<DateTime<Utc>>,
}

/// Profit-and-loss rollup for a linked qualifying + free-bet offer group.
#[derive(Clone, Debug, Serialize)]
pub struct OfferProfit {
    pub offer_group: String,
    pub title: String,
    pub book: String,
    pub qualifying_pence: i64,
    pub freebet_pence: i64,
    pub net_pence: i64,
    pub settled_pence: i64,
    pub open_pence: i64,
    pub qualifying_bets: usize,
    pub freebet_bets: usize,
    pub pending_todos: usize,
    pub status: &'static str,
    pub last_activity_at: DateTime<Utc>,
}

/// Computes per-offer profit rollups across linked qualifying and free bets plus pending to-dos.
pub fn summarize_offers(bets: &[Row<Bet>], pending_tasks: &[Row<Task>]) -> Vec<OfferProfit> {
    struct Acc {
        title: String,
        book: String,
        qualifying_pence: i64,
        freebet_pence: i64,
        net_pence: i64,
        settled_pence: i64,
        open_pence: i64,
        qualifying_bets: usize,
        freebet_bets: usize,
        open_bets: usize,
        pending_todos: usize,
        last_activity_at: DateTime<Utc>,
    }

    let mut groups: BTreeMap<String, Acc> = BTreeMap::new();
    for row in bets {
        let Some(ref group) = row.value.offer_group else {
            continue;
        };
        let amount = row
            .value
            .settlement
            .as_ref()
            .map(|s| s.net_pence)
            .or(row.value.expected_pence)
            .unwrap_or(0);
        let is_settled = row.value.settlement.is_some() || row.value.mode == Mode::Manual;
        let fallback_title = row
            .value
            .offer_label
            .clone()
            .or_else(|| row.value.task_title.clone())
            .unwrap_or_else(|| row.value.event.clone());

        let entry = groups.entry(group.clone()).or_insert_with(|| Acc {
            title: fallback_title.clone(),
            book: row.value.book.clone(),
            qualifying_pence: 0,
            freebet_pence: 0,
            net_pence: 0,
            settled_pence: 0,
            open_pence: 0,
            qualifying_bets: 0,
            freebet_bets: 0,
            open_bets: 0,
            pending_todos: 0,
            last_activity_at: row.value.logged_at,
        });
        if let Some(ref label) = row.value.offer_label
            && !label.is_empty()
        {
            entry.title = label.clone();
        }
        if entry.book.is_empty() && !row.value.book.is_empty() {
            entry.book = row.value.book.clone();
        }
        if row.value.logged_at > entry.last_activity_at {
            entry.last_activity_at = row.value.logged_at;
        }
        entry.net_pence = entry.net_pence.saturating_add(amount);
        if is_settled {
            entry.settled_pence = entry.settled_pence.saturating_add(amount);
        } else {
            entry.open_pence = entry.open_pence.saturating_add(amount);
            entry.open_bets += 1;
        }
        match row.value.mode {
            Mode::Qualifying => {
                entry.qualifying_pence = entry.qualifying_pence.saturating_add(amount);
                entry.qualifying_bets += 1;
            }
            Mode::Freebet | Mode::Boost => {
                entry.freebet_pence = entry.freebet_pence.saturating_add(amount);
                entry.freebet_bets += 1;
            }
            Mode::Manual => {}
        }
    }

    for task in pending_tasks {
        let Some(ref group) = task.value.offer_group else {
            continue;
        };
        if let Some(entry) = groups.get_mut(group) {
            entry.pending_todos += 1;
        }
    }

    let mut out: Vec<OfferProfit> = groups
        .into_iter()
        .map(|(offer_group, acc)| {
            let status = if acc.pending_todos > 0 {
                "in_progress"
            } else if acc.open_bets > 0 {
                "open"
            } else {
                "complete"
            };
            OfferProfit {
                offer_group,
                title: acc.title,
                book: acc.book,
                qualifying_pence: acc.qualifying_pence,
                freebet_pence: acc.freebet_pence,
                net_pence: acc.net_pence,
                settled_pence: acc.settled_pence,
                open_pence: acc.open_pence,
                qualifying_bets: acc.qualifying_bets,
                freebet_bets: acc.freebet_bets,
                pending_todos: acc.pending_todos,
                status,
                last_activity_at: acc.last_activity_at,
            }
        })
        .collect();
    out.sort_by_key(|item| std::cmp::Reverse(item.last_activity_at));
    out.truncate(100);
    out
}

#[derive(Serialize, Default)]
pub struct Report {
    open: Vec<Row<Bet>>,
    recent_settled: Vec<Row<Bet>>,
    withdrawals: Vec<WithdrawalRow>,
    withdrawn: Vec<WithdrawalRow>,
    realised_pence: i64,
    open_expected_pence: i64,
    overall_pence: i64,
    pending_withdrawal_pence: i64,
    compacted_count: usize,
    compacted_pence: i64,
    realised_count: usize,
    unpriced_open: usize,
    months: Vec<Month>,
    manual: ManualSummary,
    activity: ActivitySummary,
    offers: Vec<OfferProfit>,
}

/// Computes the auto-settlement net profit in pence for an unsettled bet using `strategy`.
///
/// Accumulators logged without a known cash return (`expected_pence: None`) are left open
/// for manual settlement because individual leg lay prices do not lock a combined cash outcome.
pub(crate) fn auto_settle_net_pence(bet: &Bet, strategy: ProfitStrategy) -> Option<i64> {
    if bet.mode == Mode::Manual {
        return None;
    }
    if let Some(prices) = bet.prices
        && prices.mode != Mode::Manual
        && let Ok(calc) = calculate(prices)
    {
        return Some(calc.profit_for(strategy));
    }
    bet.expected_pence
}

/// Auto-settles all unsettled, unarchived non-manual bets inside `db` using `strategy`.
pub(crate) fn auto_settle_open_bets(db: &Connection, strategy: ProfitStrategy) -> Result<usize> {
    let mut settled = 0usize;
    for mut row in store::list::<Bet>(db, "bet")? {
        if row.value.archived
            || row.value.settlement.is_some()
            || row.value.mode == Mode::Manual
        {
            continue;
        }
        let Some(net_pence) = auto_settle_net_pence(&row.value, strategy) else {
            continue;
        };
        let date = row.value.logged_at.with_timezone(&London).date_naive();
        row.value.expected_pence = Some(net_pence);
        row.value.settlement = Some(Settlement::auto(net_pence, date));
        store::put(db, "bet", &row.id, &row.value)?;
        settled = settled.saturating_add(1);
    }
    Ok(settled)
}

/// Runs `auto_settle_open_bets` on startup when `auto_log_profit` is enabled in workspace settings.
pub fn auto_settle_if_enabled(store: &Store) -> std::result::Result<usize, rusqlite::Error> {
    let mut db = store.open()?;
    let config = store::get::<maintenance::Config>(&db, "settings", "maintenance")
        .ok()
        .flatten()
        .unwrap_or_default();
    if !config.auto_log_profit {
        return Ok(0);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let settled = auto_settle_open_bets(&tx, config.profit_strategy).unwrap_or(0);
    if settled > 0 {
        tx.commit()?;
    }
    Ok(settled)
}

pub async fn report(State(app): State<Shared>) -> Result<Json<Report>> {
    let mut db = app.store.open()?;
    let logging = maintenance::read_config(&db)?;
    if logging.auto_log_profit {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let settled = auto_settle_open_bets(&tx, logging.profit_strategy)?;
        if settled > 0 {
            tx.commit()?;
        }
    }
    let tx = db.transaction()?;
    let today = Utc::now().with_timezone(&London).date_naive();
    let mut report = Report {
        months: recent_months(today),
        ..Report::default()
    };
    if let Some(history) = store::get::<CompactHistory>(&tx, "ledger", "compacted")? {
        report.compacted_pence = history
            .native
            .net_pence
            .saturating_add(history.legacy.net_pence);
        report.compacted_count = history.native.count.saturating_add(history.legacy.count);
        report.realised_pence = report.compacted_pence;
        report.realised_count = report.compacted_count;
    }
    let mut bets = store::list::<Bet>(&tx, "bet")?;
    bets.retain(|row| !row.value.archived);
    bets.sort_by_key(|row| std::cmp::Reverse(row.value.logged_at));
    let pending_tasks = store::list::<Task>(&tx, "task")?;
    report.activity = summarize_activity(&bets, today);
    report.offers = summarize_offers(&bets, &pending_tasks);
    for row in bets {
        report.add(row);
    }
    report.overall_pence = report
        .realised_pence
        .saturating_add(report.open_expected_pence);
    report.recent_settled.sort_by_key(|row| {
        let date = row
            .value
            .settlement
            .as_ref()
            .map(|entry| entry.date)
            .unwrap_or_else(|| row.value.logged_at.with_timezone(&London).date_naive());
        std::cmp::Reverse((date, row.value.logged_at))
    });
    report.recent_settled.truncate(100);
    report
        .withdrawals
        .sort_by_key(|row| std::cmp::Reverse(row.date));
    report
        .withdrawn
        .sort_by_key(|row| std::cmp::Reverse(row.withdrawal.withdrawn_at));
    report.withdrawn.truncate(100);
    Ok(Json(report))
}

impl Report {
    fn add(&mut self, row: Row<Bet>) {
        self.manual.add(&row.value);
        if let Some(settled) = &row.value.settlement {
            self.add_realised(settled.date, settled.net_pence);
            for withdrawal in &settled.withdrawals {
                self.add_withdrawal(&row, settled.date, withdrawal);
            }
            self.recent_settled.push(row);
        } else if row.value.mode == Mode::Manual {
            if let Some(amount) = row.value.expected_pence {
                self.add_realised(
                    row.value.logged_at.with_timezone(&London).date_naive(),
                    amount,
                );
            }
            self.recent_settled.push(row);
        } else {
            self.unpriced_open += usize::from(row.value.expected_pence.is_none());
            if let Some(amount) = row.value.expected_pence {
                self.open_expected_pence = self.open_expected_pence.saturating_add(amount);
                self.add_month(
                    row.value.logged_at.with_timezone(&London).date_naive(),
                    amount,
                );
            }
            self.open.push(row);
        }
    }

    fn add_realised(&mut self, date: NaiveDate, amount: i64) {
        self.realised_count = self.realised_count.saturating_add(1);
        self.realised_pence = self.realised_pence.saturating_add(amount);
        self.add_month(date, amount);
    }

    fn add_month(&mut self, date: NaiveDate, amount: i64) {
        if let Some(month) = self
            .months
            .iter_mut()
            .find(|month| month.start.year() == date.year() && month.start.month() == date.month())
        {
            month.net_pence = month.net_pence.saturating_add(amount);
            month.entries += 1;
        }
    }

    fn add_withdrawal(&mut self, row: &Row<Bet>, date: NaiveDate, withdrawal: &Withdrawal) {
        let Some(account) = account(&row.value, withdrawal.venue) else {
            return;
        };
        let entry = WithdrawalRow {
            bet_id: row.id.clone(),
            event: row.value.event.clone(),
            account: account.into(),
            date,
            withdrawal: withdrawal.clone(),
        };
        if withdrawal.withdrawn_at.is_some() {
            self.withdrawn.push(entry);
        } else {
            self.pending_withdrawal_pence = self
                .pending_withdrawal_pence
                .saturating_add(withdrawal.amount_pence);
            self.withdrawals.push(entry);
        }
    }
}

impl ManualSummary {
    fn add(&mut self, bet: &Bet) {
        let has_acca = bet
            .details
            .get("acca_legs")
            .or_else(|| bet.details.get("acca")?.get("legs"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|legs| !legs.is_empty());
        if bet.mode != Mode::Manual && (bet.fixture.is_some() || has_acca) {
            return;
        }
        let realised = bet.mode == Mode::Manual || bet.settlement.is_some();
        let amount = bet
            .settlement
            .as_ref()
            .map(|entry| entry.net_pence)
            .or(bet.expected_pence);
        let subtotal = if realised {
            &mut self.realised_pence
        } else {
            &mut self.open_expected_pence
        };
        *subtotal = subtotal.saturating_add(amount.unwrap_or_default());
        if self.recent.len() < 100 {
            self.recent.push(ManualEntry {
                event: bet.event.clone(),
                book: bet.book.clone(),
                logged_at: bet.logged_at,
                realised,
                amount_pence: amount,
            });
        }
    }
}

fn summarize_activity(bets: &[Row<Bet>], today: NaiveDate) -> ActivitySummary {
    let week_start = today - Days::new(u64::from(today.weekday().num_days_from_monday()));
    let cutoff_7 = today - Days::new(6);
    let cutoff_30 = today - Days::new(29);
    let mut this_week = 0usize;
    let mut last_7_days = 0usize;
    let mut last_30_days = 0usize;
    let mut active_days = HashSet::new();

    for row in bets {
        let day = row.value.logged_at.with_timezone(&London).date_naive();
        if day > today {
            continue;
        }
        if day >= week_start {
            this_week += 1;
        }
        if day >= cutoff_7 {
            last_7_days += 1;
        }
        if day >= cutoff_30 {
            last_30_days += 1;
            active_days.insert(day);
        }
    }

    let bets_per_week = ((last_30_days as f64 * 7.0 / 30.0) * 10.0).round() / 10.0;
    ActivitySummary {
        this_week,
        last_7_days,
        last_30_days,
        active_days_30d: active_days.len(),
        bets_per_week,
        last_logged_at: bets.first().map(|row| row.value.logged_at),
    }
}

/// Computes rolling 6-month calendar buckets ending at the current UK month.
fn recent_months(today: NaiveDate) -> Vec<Month> {
    let month = today.with_day(1).unwrap_or(today);
    (0..6)
        .rev()
        .filter_map(|back| month.checked_sub_months(Months::new(back)))
        .map(|start| Month {
            start,
            net_pence: 0,
            entries: 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn includes_legacy_manual_entries_once_using_the_actual_settlement() {
        let bet: Bet = serde_json::from_value(json!({
            "book": "", "event": "Manual adjustment", "selection": "", "mode": "manual",
            "logged_at": "2026-12-10T12:00:00Z", "expected_pence": 100,
            "settlement": {"net_pence": 250, "date": "2026-12-10"}
        }))
        .unwrap();
        let mut report = Report {
            months: recent_months(NaiveDate::from_ymd_opt(2026, 12, 11).unwrap()),
            ..Report::default()
        };
        report.add(Row {
            id: "manual".into(),
            value: bet,
        });
        assert_eq!(report.realised_pence, 250);
        assert_eq!(report.manual.realised_pence, 250);
        assert_eq!(report.months.last().unwrap().net_pence, 250);
        assert_eq!(report.realised_count, 1);
    }

    #[test]
    fn summarizes_weekly_counts_active_days_and_cadence() {
        let make = |id: &str, at: &str| Row {
            id: id.into(),
            value: serde_json::from_value::<Bet>(json!({
                "book": "coral", "event": "Match", "selection": "Home",
                "mode": "qualifying", "logged_at": at, "expected_pence": -40
            }))
            .unwrap(),
        };
        // Saturday 2026-12-12 (week started Monday 2026-12-07)
        let today = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let bets = vec![
            make("1", "2026-12-12T10:00:00Z"),
            make("2", "2026-12-11T18:00:00Z"),
            make("3", "2026-12-11T12:00:00Z"),
            make("4", "2026-12-06T12:00:00Z"),
            make("5", "2026-11-20T12:00:00Z"),
            make("6", "2026-10-01T12:00:00Z"),
        ];
        let activity = summarize_activity(&bets, today);
        assert_eq!(activity.this_week, 3);
        assert_eq!(activity.last_7_days, 4);
        assert_eq!(activity.last_30_days, 5);
        assert_eq!(activity.active_days_30d, 4);
        assert_eq!(activity.bets_per_week, 1.2);
        assert!(activity.last_logged_at.is_some());
    }

    #[test]
    fn monthly_profit_and_loss_includes_open_estimates_and_settled_entries() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let mut report = Report {
            months: recent_months(today),
            ..Report::default()
        };
        let open_nov: Bet = serde_json::from_value(json!({
            "book": "coral", "event": "Nov open", "selection": "Home",
            "mode": "freebet", "logged_at": "2026-11-20T12:00:00Z", "expected_pence": 750
        }))
        .unwrap();
        let settled_nov: Bet = serde_json::from_value(json!({
            "book": "coral", "event": "Nov settled", "selection": "Home",
            "mode": "qualifying", "logged_at": "2026-11-18T12:00:00Z", "expected_pence": -50,
            "settlement": { "net_pence": -45, "date": "2026-11-19" }
        }))
        .unwrap();
        let open_dec: Bet = serde_json::from_value(json!({
            "book": "kwiff", "event": "Dec open", "selection": "",
            "mode": "qualifying", "logged_at": "2026-12-12T20:26:00Z", "expected_pence": -12
        }))
        .unwrap();
        report.add(Row { id: "1".into(), value: open_nov });
        report.add(Row { id: "2".into(), value: settled_nov });
        report.add(Row { id: "3".into(), value: open_dec });

        let nov = report.months.iter().find(|m| m.start == NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()).unwrap();
        let dec = report.months.iter().find(|m| m.start == NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()).unwrap();
        assert_eq!(nov.net_pence, 705);
        assert_eq!(nov.entries, 2);
        assert_eq!(dec.net_pence, -12);
        assert_eq!(dec.entries, 1);
    }
}
