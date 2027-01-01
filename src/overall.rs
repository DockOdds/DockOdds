//! ============================================================================
//! Module:      crate::overall
//! Purpose:     Multi-user Overall manager rollup and visibility controls.
//! Details:     Aggregates profit & loss, monthly totals, individual bets,
//!              pending to-dos, funded bookmaker/exchange balances, and pending
//!              withdrawals across included user profiles on the shared SQLite
//!              store while enforcing manager-configured profile, section, and
//!              per-bet visibility rules.
//! ============================================================================

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use chrono_tz::Europe::London;
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{
    books::{AccountBalance, Book},
    calculator::Mode,
    ledger::{
        Bet,
        review::{CompactHistory, Venue},
    },
    profiles,
    server::{App, Error, Result, Shared},
    store::{self, DEFAULT_PROFILE_ID, PROFILE_META_KIND, PROFILE_RECORD_KIND},
    tasks::Task,
};

/// Record key under `PROFILE_META_KIND` storing manager visibility preferences.
const OVERALL_VISIBILITY_KEY: &str = "overall-visibility";
/// Maximum number of profiles allowed in `hidden_profiles`.
const MAX_HIDDEN_PROFILES: usize = 32;
/// Maximum number of recent bets returned in one Overall manager snapshot.
const MAX_OVERALL_BETS: usize = 250;
/// Maximum number of monthly P&L rows returned in one Overall manager snapshot.
const MAX_OVERALL_MONTHS: usize = 24;

fn default_true() -> bool {
    true
}

/// Manager-configured visibility settings for the multi-user Overall view.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct OverallVisibility {
    /// Profile IDs excluded from the Overall manager view (empty = all users included).
    #[serde(default)]
    pub hidden_profiles: Vec<String>,
    #[serde(default = "default_true")]
    pub show_profit: bool,
    #[serde(default = "default_true")]
    pub show_bets: bool,
    #[serde(default = "default_true")]
    pub show_todos: bool,
    #[serde(default = "default_true")]
    pub show_balances: bool,
    #[serde(default = "default_true")]
    pub show_withdrawals: bool,
    /// When `true`, individually hidden bets are returned in `bets` (flagged `hidden_from_overall: true`)
    /// so the manager can audit or unhide them; they remain excluded from profit totals.
    #[serde(default)]
    pub include_hidden_bets: bool,
}

impl Default for OverallVisibility {
    fn default() -> Self {
        Self {
            hidden_profiles: Vec::new(),
            show_profit: true,
            show_bets: true,
            show_todos: true,
            show_balances: true,
            show_withdrawals: true,
            include_hidden_bets: false,
        }
    }
}

impl OverallVisibility {
    /// Validates and deduplicates `hidden_profiles` within fixed bounds.
    pub fn validated(mut self) -> Result<Self> {
        if self.hidden_profiles.len() > MAX_HIDDEN_PROFILES {
            return Err(Error::bad("Too many hidden user profiles specified."));
        }
        // Avoid user-derived capacity hints so static analysis never sees untrusted allocation size.
        let mut seen: HashSet<String> = HashSet::new();
        let mut clean: Vec<String> = Vec::new();
        for raw in self.hidden_profiles.drain(..).take(MAX_HIDDEN_PROFILES) {
            let trimmed = raw.trim();
            if !store::is_valid_profile_id(trimmed) {
                return Err(Error::bad("Choose valid user profile IDs."));
            }
            if seen.insert(trimmed.to_owned()) {
                clean.push(trimmed.to_owned());
            }
        }
        self.hidden_profiles = clean;
        Ok(self)
    }
}

#[derive(Debug, Deserialize)]
pub struct BetVisibilityInput {
    pub hidden: bool,
}

#[derive(Debug, Deserialize)]
pub struct BulkBetVisibilityInput {
    #[serde(default)]
    pub profile_id: Option<String>,
    pub hidden: bool,
}

#[derive(Debug, Serialize)]
pub struct OverallTotals {
    pub included_users: usize,
    pub total_users: usize,
    pub realised_pence: i64,
    pub open_expected_pence: i64,
    pub total_pence: i64,
    pub settled_count: usize,
    pub open_count: usize,
    pub hidden_bet_count: usize,
    pub pending_todos_count: usize,
    pub cash_pence: i64,
    pub free_bet_pence: i64,
    pub pending_withdrawal_pence: i64,
}

#[derive(Debug, Serialize)]
pub struct OverallUserRow {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub active: bool,
    pub included: bool,
    pub book_count: usize,
    pub good_count: usize,
    pub settled_count: usize,
    pub open_count: usize,
    pub hidden_bet_count: usize,
    pub realised_pence: i64,
    pub open_expected_pence: i64,
    pub total_pence: i64,
    pub pending_todos_count: usize,
    pub cash_pence: i64,
    pub free_bet_pence: i64,
    pub pending_withdrawal_pence: i64,
}

#[derive(Debug, Serialize)]
pub struct OverallMonth {
    pub month: NaiveDate,
    pub settled_pence: i64,
    pub open_pence: i64,
    pub total_pence: i64,
    pub bet_count: usize,
}

#[derive(Debug, Serialize)]
pub struct OverallBetRow {
    pub profile_id: String,
    pub profile_name: String,
    pub bet_id: String,
    pub book: String,
    pub book_name: String,
    pub event: String,
    pub selection: String,
    pub mode: Mode,
    pub logged_at: DateTime<Utc>,
    pub stake_pounds: Option<f64>,
    pub back: Option<f64>,
    pub lay: Option<f64>,
    pub settled: bool,
    pub settled_date: Option<NaiveDate>,
    pub pence: Option<i64>,
    pub hidden_from_overall: bool,
}

#[derive(Debug, Serialize)]
pub struct OverallTodoRow {
    pub profile_id: String,
    pub profile_name: String,
    pub task_id: String,
    pub book: String,
    pub book_name: String,
    pub title: String,
    pub mode: Mode,
    pub stake: Option<f64>,
    pub due: Option<NaiveDate>,
    pub offer_label: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct OverallBalanceRow {
    pub profile_id: String,
    pub profile_name: String,
    pub kind: &'static str,
    pub account_id: String,
    pub account_name: String,
    pub cash_pence: i64,
    pub free_bet_pence: i64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct OverallWithdrawalRow {
    pub profile_id: String,
    pub profile_name: String,
    pub bet_id: String,
    pub event: String,
    pub venue: Venue,
    pub account: String,
    pub account_name: String,
    pub date: NaiveDate,
    pub amount_pence: i64,
}

#[derive(Debug, Serialize)]
pub struct OverallReport {
    pub visibility: OverallVisibility,
    pub totals: OverallTotals,
    pub users: Vec<OverallUserRow>,
    pub months: Vec<OverallMonth>,
    pub bets: Vec<OverallBetRow>,
    pub todos: Vec<OverallTodoRow>,
    pub balances: Vec<OverallBalanceRow>,
    pub withdrawals: Vec<OverallWithdrawalRow>,
}

fn read_visibility(db: &Connection) -> Result<OverallVisibility> {
    Ok(
        store::get::<OverallVisibility>(db, PROFILE_META_KIND, OVERALL_VISIBILITY_KEY)?
            .unwrap_or_default(),
    )
}

fn exchange_label(id: &str) -> String {
    match id {
        "smarkets" => "Smarkets".to_owned(),
        "betfair_ex_uk" | "betfair" => "Betfair Exchange".to_owned(),
        "matchbook" => "Matchbook".to_owned(),
        other => other.to_owned(),
    }
}

fn month_start(date: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap_or(date)
}

fn profile_exists(db: &Connection, profile_id: &str) -> Result<bool> {
    if profile_id == DEFAULT_PROFILE_ID {
        return Ok(true);
    }
    if !store::is_valid_profile_id(profile_id) {
        return Ok(false);
    }
    Ok(store::get::<profiles::ProfileRecord>(db, PROFILE_RECORD_KIND, profile_id)?.is_some())
}

/// Builds the full multi-user Overall manager report from a single read-consistent SQLite view.
pub fn build_report(app: &App, db: &Connection) -> Result<OverallReport> {
    let visibility = read_visibility(db)?;
    let hidden_set: HashSet<&str> = visibility
        .hidden_profiles
        .iter()
        .map(String::as_str)
        .collect();
    let profile_board = profiles::board(app, db)?;

    let mut users = Vec::with_capacity(profile_board.items.len());
    let mut month_map: BTreeMap<NaiveDate, (i64, i64, usize)> = BTreeMap::new();
    let mut bets_out: Vec<OverallBetRow> = Vec::new();
    let mut todos_out: Vec<OverallTodoRow> = Vec::new();
    let mut balances_out: Vec<OverallBalanceRow> = Vec::new();
    let mut withdrawals_out: Vec<OverallWithdrawalRow> = Vec::new();

    let mut totals = OverallTotals {
        included_users: 0,
        total_users: profile_board.items.len(),
        realised_pence: 0,
        open_expected_pence: 0,
        total_pence: 0,
        settled_count: 0,
        open_count: 0,
        hidden_bet_count: 0,
        pending_todos_count: 0,
        cash_pence: 0,
        free_bet_pence: 0,
        pending_withdrawal_pence: 0,
    };

    for profile in &profile_board.items {
        let included = !hidden_set.contains(profile.id.as_str());
        let book_rows = store::list_for::<Book>(db, &profile.id, "book")?;
        let book_names: HashMap<String, String> = book_rows
            .into_iter()
            .map(|row| (row.id, row.value.name))
            .collect();
        let resolve_book = |id: &str| -> String {
            book_names
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.to_owned())
        };

        let compacted = store::get_for::<CompactHistory>(db, &profile.id, "ledger", "compacted")?
            .unwrap_or_default();
        let mut user_realised = compacted
            .native
            .net_pence
            .saturating_add(compacted.legacy.net_pence);
        let mut user_settled_count = compacted
            .native
            .count
            .saturating_add(compacted.legacy.count);
        let mut user_open_expected: i64 = 0;
        let mut user_open_count: usize = 0;
        let mut user_hidden_bets: usize = 0;
        let mut user_pending_withdrawal: i64 = 0;

        for row in store::list_for::<Bet>(db, &profile.id, "bet")? {
            if row.value.archived {
                continue;
            }
            let bet = row.value;
            let hidden = bet.hidden_from_overall;
            if hidden {
                user_hidden_bets = user_hidden_bets.saturating_add(1);
            }

            let effective = bet.effective_pence();
            let settled_date = bet.settlement.as_ref().map(|s| s.date);
            let is_settled = settled_date.is_some() || bet.mode == Mode::Manual;
            let bet_date = settled_date
                .unwrap_or_else(|| bet.logged_at.with_timezone(&London).date_naive());

            if !hidden {
                if let Some(net) = effective {
                    if is_settled {
                        user_realised = user_realised.saturating_add(net);
                        user_settled_count = user_settled_count.saturating_add(1);
                    } else {
                        user_open_expected = user_open_expected.saturating_add(net);
                        user_open_count = user_open_count.saturating_add(1);
                    }
                    if included && visibility.show_profit {
                        let bucket = month_map.entry(month_start(bet_date)).or_insert((0, 0, 0));
                        if is_settled {
                            bucket.0 = bucket.0.saturating_add(net);
                        } else {
                            bucket.1 = bucket.1.saturating_add(net);
                        }
                        bucket.2 = bucket.2.saturating_add(1);
                    }
                } else if !is_settled {
                    user_open_count = user_open_count.saturating_add(1);
                }

                if let Some(ref settled) = bet.settlement {
                    for w in &settled.withdrawals {
                        if w.withdrawn_at.is_none() && w.amount_pence > 0 {
                            user_pending_withdrawal =
                                user_pending_withdrawal.saturating_add(w.amount_pence);
                            if included && visibility.show_withdrawals {
                                let (account, account_name) = match w.venue {
                                    Venue::Bookmaker => {
                                        (bet.book.clone(), resolve_book(&bet.book))
                                    }
                                    Venue::Exchange => {
                                        let ex = bet.exchange.clone().unwrap_or_default();
                                        let label = exchange_label(&ex);
                                        (ex, label)
                                    }
                                };
                                withdrawals_out.push(OverallWithdrawalRow {
                                    profile_id: profile.id.clone(),
                                    profile_name: profile.name.clone(),
                                    bet_id: row.id.clone(),
                                    event: bet.event.clone(),
                                    venue: w.venue,
                                    account,
                                    account_name,
                                    date: settled.date,
                                    amount_pence: w.amount_pence,
                                });
                            }
                        }
                    }
                }
            }

            if included && visibility.show_bets && (!hidden || visibility.include_hidden_bets) {
                bets_out.push(OverallBetRow {
                    profile_id: profile.id.clone(),
                    profile_name: profile.name.clone(),
                    bet_id: row.id,
                    book_name: resolve_book(&bet.book),
                    book: bet.book.clone(),
                    event: bet.event.clone(),
                    selection: bet.selection.clone(),
                    mode: bet.mode,
                    logged_at: bet.logged_at,
                    stake_pounds: bet.stake_pounds(),
                    back: bet.prices.map(|p| p.back),
                    lay: bet.prices.map(|p| p.lay),
                    settled: is_settled,
                    settled_date,
                    pence: effective,
                    hidden_from_overall: hidden,
                });
            }
        }

        let tasks = store::list_for::<Task>(db, &profile.id, "task")?;
        let user_todos_count = tasks.len();
        if included && visibility.show_todos {
            for row in tasks {
                todos_out.push(OverallTodoRow {
                    profile_id: profile.id.clone(),
                    profile_name: profile.name.clone(),
                    task_id: row.id,
                    book_name: resolve_book(&row.value.book),
                    book: row.value.book,
                    title: row.value.title,
                    mode: row.value.mode,
                    stake: row.value.stake,
                    due: row.value.plan.due,
                    offer_label: row.value.offer_label,
                });
            }
        }

        let mut user_cash_pence: i64 = 0;
        let mut user_free_bet_pence: i64 = 0;
        for row in store::list_for::<AccountBalance>(db, &profile.id, "book-balance")? {
            let cash = row.value.balance_pence.max(0);
            let fb = row.value.free_bet_pence.unwrap_or(0).max(0);
            user_cash_pence = user_cash_pence.saturating_add(cash);
            user_free_bet_pence = user_free_bet_pence.saturating_add(fb);
            if included && visibility.show_balances && (cash > 0 || fb > 0) {
                balances_out.push(OverallBalanceRow {
                    profile_id: profile.id.clone(),
                    profile_name: profile.name.clone(),
                    kind: "bookmaker",
                    account_name: resolve_book(&row.id),
                    account_id: row.id,
                    cash_pence: cash,
                    free_bet_pence: fb,
                    updated_at: row.value.updated_at,
                });
            }
        }
        for row in store::list_for::<AccountBalance>(db, &profile.id, "exchange-balance")? {
            let cash = row.value.balance_pence.max(0);
            user_cash_pence = user_cash_pence.saturating_add(cash);
            if included && visibility.show_balances && cash > 0 {
                balances_out.push(OverallBalanceRow {
                    profile_id: profile.id.clone(),
                    profile_name: profile.name.clone(),
                    kind: "exchange",
                    account_name: exchange_label(&row.id),
                    account_id: row.id,
                    cash_pence: cash,
                    free_bet_pence: 0,
                    updated_at: row.value.updated_at,
                });
            }
        }

        let user_total_pence = user_realised.saturating_add(user_open_expected);
        if included {
            totals.included_users = totals.included_users.saturating_add(1);
            totals.realised_pence = totals.realised_pence.saturating_add(user_realised);
            totals.open_expected_pence =
                totals.open_expected_pence.saturating_add(user_open_expected);
            totals.total_pence = totals.total_pence.saturating_add(user_total_pence);
            totals.settled_count = totals.settled_count.saturating_add(user_settled_count);
            totals.open_count = totals.open_count.saturating_add(user_open_count);
            totals.hidden_bet_count = totals.hidden_bet_count.saturating_add(user_hidden_bets);
            totals.pending_todos_count =
                totals.pending_todos_count.saturating_add(user_todos_count);
            totals.cash_pence = totals.cash_pence.saturating_add(user_cash_pence);
            totals.free_bet_pence = totals.free_bet_pence.saturating_add(user_free_bet_pence);
            totals.pending_withdrawal_pence = totals
                .pending_withdrawal_pence
                .saturating_add(user_pending_withdrawal);
        }

        users.push(OverallUserRow {
            id: profile.id.clone(),
            name: profile.name.clone(),
            is_default: profile.is_default,
            active: profile.active,
            included,
            book_count: profile.book_count,
            good_count: profile.good_count,
            settled_count: user_settled_count,
            open_count: user_open_count,
            hidden_bet_count: user_hidden_bets,
            realised_pence: user_realised,
            open_expected_pence: user_open_expected,
            total_pence: user_total_pence,
            pending_todos_count: user_todos_count,
            cash_pence: user_cash_pence,
            free_bet_pence: user_free_bet_pence,
            pending_withdrawal_pence: user_pending_withdrawal,
        });
    }

    let mut months: Vec<OverallMonth> = month_map
        .into_iter()
        .rev()
        .take(MAX_OVERALL_MONTHS)
        .map(|(month, (settled_pence, open_pence, bet_count))| OverallMonth {
            month,
            settled_pence,
            open_pence,
            total_pence: settled_pence.saturating_add(open_pence),
            bet_count,
        })
        .collect();
    if !visibility.show_profit {
        months.clear();
    }

    bets_out.sort_by(|a, b| {
        b.logged_at
            .cmp(&a.logged_at)
            .then_with(|| a.bet_id.cmp(&b.bet_id))
    });
    bets_out.truncate(MAX_OVERALL_BETS);

    todos_out.sort_by(|a, b| {
        a.due
            .is_none()
            .cmp(&b.due.is_none())
            .then(a.due.cmp(&b.due))
            .then(a.profile_name.cmp(&b.profile_name))
            .then(a.title.cmp(&b.title))
    });

    balances_out.sort_by(|a, b| {
        b.cash_pence
            .saturating_add(b.free_bet_pence)
            .cmp(&a.cash_pence.saturating_add(a.free_bet_pence))
            .then(a.account_name.cmp(&b.account_name))
    });

    withdrawals_out.sort_by(|a, b| {
        b.date
            .cmp(&a.date)
            .then(b.amount_pence.cmp(&a.amount_pence))
            .then(a.bet_id.cmp(&b.bet_id))
    });

    Ok(OverallReport {
        visibility,
        totals,
        users,
        months,
        bets: bets_out,
        todos: todos_out,
        balances: balances_out,
        withdrawals: withdrawals_out,
    })
}

/// HTTP handler for `GET /api/overall`; returns the multi-user manager overview.
pub async fn report(State(app): State<Shared>) -> Result<Json<OverallReport>> {
    let mut db = app.store.open()?;
    let tx = db.transaction()?;
    Ok(Json(build_report(&app, &tx)?))
}

/// HTTP handler for `PUT /api/overall/visibility`; saves manager profile/section visibility rules.
pub async fn save_visibility(
    State(app): State<Shared>,
    Json(input): Json<OverallVisibility>,
) -> Result<Json<OverallReport>> {
    let clean = input.validated()?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    store::put(&tx, PROFILE_META_KIND, OVERALL_VISIBILITY_KEY, &clean)?;
    tx.commit()?;
    let tx = db.transaction()?;
    Ok(Json(build_report(&app, &tx)?))
}

/// HTTP handler for `PUT /api/overall/bets/{profile_id}/{bet_id}/visibility`;
/// shows or hides an individual bet from the Overall manager rollup.
pub async fn set_bet_visibility(
    State(app): State<Shared>,
    Path((profile_id, bet_id)): Path<(String, String)>,
    Json(input): Json<BetVisibilityInput>,
) -> Result<Json<OverallReport>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !profile_exists(&tx, &profile_id)? {
        return Err(Error(StatusCode::NOT_FOUND, "User profile not found."));
    }
    let mut bet = store::get_for::<Bet>(&tx, &profile_id, "bet", &bet_id)?
        .ok_or(Error(StatusCode::NOT_FOUND, "Bet not found."))?;
    bet.hidden_from_overall = input.hidden;
    store::put_for(&tx, &profile_id, "bet", &bet_id, &bet)?;
    tx.commit()?;
    let tx = db.transaction()?;
    Ok(Json(build_report(&app, &tx)?))
}

/// HTTP handler for `PUT /api/bets/{id}/visibility`;
/// shows or hides an individual bet in the currently active user profile from Overall.
pub async fn set_active_bet_visibility(
    State(app): State<Shared>,
    Path(bet_id): Path<String>,
    Json(input): Json<BetVisibilityInput>,
) -> Result<StatusCode> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut bet = store::get::<Bet>(&tx, "bet", &bet_id)?
        .ok_or(Error(StatusCode::NOT_FOUND, "Bet not found."))?;
    bet.hidden_from_overall = input.hidden;
    store::put(&tx, "bet", &bet_id, &bet)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `PUT /api/overall/bets/bulk-visibility`;
/// shows or hides all active bets for one user profile (or all profiles when `profile_id` is omitted).
pub async fn bulk_bet_visibility(
    State(app): State<Shared>,
    Json(input): Json<BulkBetVisibilityInput>,
) -> Result<Json<OverallReport>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let targets: Vec<String> = if let Some(ref pid) = input.profile_id {
        if !profile_exists(&tx, pid)? {
            return Err(Error(StatusCode::NOT_FOUND, "User profile not found."));
        }
        vec![pid.clone()]
    } else {
        profiles::board(&app, &tx)?
            .items
            .into_iter()
            .map(|item| item.id)
            .collect()
    };

    for pid in targets {
        for mut row in store::list_for::<Bet>(&tx, &pid, "bet")? {
            if !row.value.archived && row.value.hidden_from_overall != input.hidden {
                row.value.hidden_from_overall = input.hidden;
                store::put_for(&tx, &pid, "bet", &row.id, &row.value)?;
            }
        }
    }
    tx.commit()?;
    let tx = db.transaction()?;
    Ok(Json(build_report(&app, &tx)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_deduplicates_overall_visibility_config() {
        let valid = OverallVisibility {
            hidden_profiles: vec![
                "default".into(),
                "p_0123456789ab".into(),
                "default".into(),
            ],
            show_profit: true,
            show_bets: false,
            show_todos: true,
            show_balances: false,
            show_withdrawals: true,
            include_hidden_bets: true,
        }
        .validated()
        .unwrap();
        assert_eq!(valid.hidden_profiles, vec!["default", "p_0123456789ab"]);
        assert!(!valid.show_bets);
        assert!(valid.include_hidden_bets);

        let invalid = OverallVisibility {
            hidden_profiles: vec!["../bad".into()],
            ..OverallVisibility::default()
        }
        .validated();
        assert!(invalid.is_err());

        let too_many = OverallVisibility {
            hidden_profiles: (0..=MAX_HIDDEN_PROFILES)
                .map(|i| format!("p_{i:012x}"))
                .collect(),
            ..OverallVisibility::default()
        }
        .validated();
        assert!(too_many.is_err());
    }
}
