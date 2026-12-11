use std::collections::BTreeMap;

use axum::{
    Json,
    extract::State,
    http::header,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, SecondsFormat, Utc};
use chrono_tz::Europe::London;
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::{
    calculator::{Calculation, Mode, Prices, pence},
    server::{Result, Shared},
    store,
};

#[derive(Debug, Serialize)]
pub struct StoredCalculation {
    pub id: String,
    pub calculated_at: String,
    pub mode: String,
    pub stake: f64,
    pub back: f64,
    pub lay: f64,
    pub commission: f64,
    pub stake_returned: bool,
    pub lay_stake: f64,
    pub liability: f64,
    pub cash: f64,
    pub win_pence: i64,
    pub lose_pence: i64,
    pub expected_pence: i64,
}

#[derive(Debug, Serialize)]
pub struct DailySummary {
    pub day: String,
    pub count: usize,
    pub total_stake_pence: i64,
    pub total_expected_pence: i64,
    pub best_expected_pence: i64,
    pub worst_expected_pence: i64,
}

#[derive(Debug, Default, Serialize)]
pub struct SummaryTotals {
    pub condensed_count: usize,
    pub condensed_stake_pence: i64,
    pub condensed_expected_pence: i64,
}

#[derive(Debug, Serialize)]
pub struct Overview {
    pub raw_count: usize,
    pub recent: Vec<StoredCalculation>,
    pub summaries: Vec<DailySummary>,
    pub totals: SummaryTotals,
}

pub fn record(db: &Connection, prices: Prices, result: &Calculation) -> Result<()> {
    record_at(db, prices, result, Utc::now())
}

pub fn record_at(
    db: &Connection,
    prices: Prices,
    result: &Calculation,
    at: DateTime<Utc>,
) -> Result<()> {
    let timestamp = format_timestamp(at);
    let mode = mode_key(prices.mode);
    db.execute(
        "INSERT INTO calculations (
            id, calculated_at, mode, stake, back, lay, commission, stake_returned,
            lay_stake, liability, cash, win_pence, lose_pence, expected_pence
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            store::id(),
            timestamp,
            mode,
            prices.stake,
            prices.back,
            prices.lay,
            prices.commission,
            i64::from(prices.stake_returned),
            result.lay_stake,
            result.liability,
            result.cash,
            pence(result.win),
            pence(result.lose),
            result.expected_pence,
        ],
    )?;
    Ok(())
}

pub fn overview(db: &Connection) -> Result<Overview> {
    let raw_count: i64 = db.query_row("SELECT COUNT(*) FROM calculations", [], |row| row.get(0))?;
    let recent = recent_rows(db, 50)?;
    let summaries = summary_rows(db, 90)?;
    let (condensed_count, condensed_stake_pence, condensed_expected_pence): (i64, i64, i64) = db
        .query_row(
            "SELECT COALESCE(SUM(count), 0),
                    COALESCE(SUM(total_stake_pence), 0),
                    COALESCE(SUM(total_expected_pence), 0)
             FROM calculation_summaries",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
    Ok(Overview {
        raw_count: raw_count.max(0) as usize,
        recent,
        summaries,
        totals: SummaryTotals {
            condensed_count: condensed_count.max(0) as usize,
            condensed_stake_pence,
            condensed_expected_pence,
        },
    })
}

pub fn condense_before(db: &Connection, cutoff: DateTime<Utc>) -> Result<usize> {
    let limit = format_timestamp(cutoff);
    let mut statement = db.prepare(
        "SELECT id, calculated_at, stake, expected_pence
         FROM calculations
         WHERE calculated_at < ?1",
    )?;
    let rows: Vec<(String, String, f64, i64)> = statement
        .query_map([&limit], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        return Ok(0);
    }

    let mut by_day: BTreeMap<String, (usize, i64, i64, i64, i64)> = BTreeMap::new();
    for (_, timestamp, stake, expected_pence) in &rows {
        let day = uk_day(timestamp);
        let stake_pence = pence(*stake);
        by_day
            .entry(day)
            .and_modify(|bucket| {
                bucket.0 += 1;
                bucket.1 = bucket.1.saturating_add(stake_pence);
                bucket.2 = bucket.2.saturating_add(*expected_pence);
                bucket.3 = bucket.3.max(*expected_pence);
                bucket.4 = bucket.4.min(*expected_pence);
            })
            .or_insert((1, stake_pence, *expected_pence, *expected_pence, *expected_pence));
    }

    for (day, (count, stake_pence, expected_pence, best, worst)) in by_day {
        db.execute(
            "INSERT INTO calculation_summaries (
                day, count, total_stake_pence, total_expected_pence,
                best_expected_pence, worst_expected_pence
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(day) DO UPDATE SET
                count = calculation_summaries.count + excluded.count,
                total_stake_pence = calculation_summaries.total_stake_pence + excluded.total_stake_pence,
                total_expected_pence = calculation_summaries.total_expected_pence + excluded.total_expected_pence,
                best_expected_pence = MAX(calculation_summaries.best_expected_pence, excluded.best_expected_pence),
                worst_expected_pence = MIN(calculation_summaries.worst_expected_pence, excluded.worst_expected_pence)",
            params![day, count as i64, stake_pence, expected_pence, best, worst],
        )?;
    }

    let deleted = db.execute("DELETE FROM calculations WHERE calculated_at < ?1", [&limit])?;
    Ok(deleted)
}

pub async fn list(State(app): State<Shared>) -> Result<Json<Overview>> {
    let db = app.store.open()?;
    Ok(Json(overview(&db)?))
}

pub async fn export_csv(State(app): State<Shared>) -> Result<Response> {
    let db = app.store.open()?;
    let raw = recent_rows(&db, 10_000)?;
    let summaries = summary_rows(&db, 3_650)?;
    let mut csv = String::from(
        "record_type,date_or_timestamp,mode,count,stake_gbp,back_odds,lay_odds,commission_pct,stake_returned,lay_stake_gbp,liability_gbp,cash_gbp,win_gbp,lose_gbp,expected_gbp\n",
    );
    for row in raw {
        csv.push_str(&format!(
            "calculation,{},{},1,{:.2},{},{},{},{},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2}\n",
            row.calculated_at,
            row.mode,
            row.stake,
            row.back,
            row.lay,
            row.commission,
            row.stake_returned,
            row.lay_stake,
            row.liability,
            row.cash,
            row.win_pence as f64 / 100.0,
            row.lose_pence as f64 / 100.0,
            row.expected_pence as f64 / 100.0,
        ));
    }
    for day in summaries {
        csv.push_str(&format!(
            "daily_summary,{},condensed,{},{:.2},,,,,,,,,,{:.2}\n",
            day.day,
            day.count,
            day.total_stake_pence as f64 / 100.0,
            day.total_expected_pence as f64 / 100.0,
        ));
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"dockodds-calculations.csv\"",
            ),
        ],
        csv,
    )
        .into_response())
}

fn recent_rows(db: &Connection, limit: usize) -> Result<Vec<StoredCalculation>> {
    let mut statement = db.prepare(
        "SELECT id, calculated_at, mode, stake, back, lay, commission, stake_returned,
                lay_stake, liability, cash, win_pence, lose_pence, expected_pence
         FROM calculations
         ORDER BY calculated_at DESC
         LIMIT ?1",
    )?;
    let rows = statement
        .query_map([limit as i64], |row| {
            Ok(StoredCalculation {
                id: row.get(0)?,
                calculated_at: row.get(1)?,
                mode: row.get(2)?,
                stake: row.get(3)?,
                back: row.get(4)?,
                lay: row.get(5)?,
                commission: row.get(6)?,
                stake_returned: row.get::<_, i64>(7)? != 0,
                lay_stake: row.get(8)?,
                liability: row.get(9)?,
                cash: row.get(10)?,
                win_pence: row.get(11)?,
                lose_pence: row.get(12)?,
                expected_pence: row.get(13)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn summary_rows(db: &Connection, limit: usize) -> Result<Vec<DailySummary>> {
    let mut statement = db.prepare(
        "SELECT day, count, total_stake_pence, total_expected_pence,
                best_expected_pence, worst_expected_pence
         FROM calculation_summaries
         ORDER BY day DESC
         LIMIT ?1",
    )?;
    let rows = statement
        .query_map([limit as i64], |row| {
            Ok(DailySummary {
                day: row.get(0)?,
                count: row.get::<_, i64>(1)?.max(0) as usize,
                total_stake_pence: row.get(2)?,
                total_expected_pence: row.get(3)?,
                best_expected_pence: row.get(4)?,
                worst_expected_pence: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn format_timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn uk_day(timestamp: &str) -> String {
    DateTime::parse_from_rfc3339(timestamp)
        .map(|at| at.with_timezone(&London).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|_| timestamp.chars().take(10).collect())
}

fn mode_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Qualifying => "qualifying",
        Mode::Freebet => "freebet",
        Mode::Manual => "manual",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{calculator::calculate, store::Store};
    use chrono::TimeZone;

    #[test]
    fn stores_and_condenses_old_calculations_into_daily_summaries() {
        let dir = std::env::temp_dir().join(format!("dockodds-calcs-{}", store::id()));
        let store = Store::new(&dir).unwrap();
        let db = store.open().unwrap();

        let prices = Prices {
            back: 3.0,
            lay: 3.1,
            stake: 10.0,
            commission: 2.0,
            mode: Mode::Qualifying,
            stake_returned: false,
        };
        let result = calculate(prices).unwrap();

        let old_one = Utc.with_ymd_and_hms(2026, 11, 1, 10, 0, 0).unwrap();
        let old_two = Utc.with_ymd_and_hms(2026, 11, 1, 14, 0, 0).unwrap();
        let recent = Utc.with_ymd_and_hms(2026, 12, 10, 12, 0, 0).unwrap();
        record_at(&db, prices, &result, old_one).unwrap();
        record_at(&db, prices, &result, old_two).unwrap();
        record_at(&db, prices, &result, recent).unwrap();

        let cutoff = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let condensed = condense_before(&db, cutoff).unwrap();
        assert_eq!(condensed, 2);

        let report = overview(&db).unwrap();
        assert_eq!(report.raw_count, 1);
        assert_eq!(report.summaries.len(), 1);
        assert_eq!(report.summaries[0].day, "2026-11-01");
        assert_eq!(report.summaries[0].count, 2);
        assert_eq!(report.summaries[0].total_stake_pence, 2000);
        assert_eq!(report.summaries[0].total_expected_pence, result.expected_pence * 2);
        assert_eq!(report.totals.condensed_count, 2);

        let _ = std::fs::remove_dir_all(dir);
    }
}
