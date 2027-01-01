//! ============================================================================
//! Module:      crate::ledger::accas
//! Purpose:     Log a placed accumulator and complete its linked to-do.
//! Details:     Validate saved selections atomically. Individual lay quotes do
//!              not establish a cash return, so settlement needs the actual net.
//! ============================================================================

use std::collections::BTreeMap;

use axum::{Json, extract::State};
use chrono::Utc;
use rusqlite::TransactionBehavior;
use serde::Deserialize;

use crate::{
    odds::accas::{Pick, Request},
    server::{Error, Result, Shared},
    settings::Exchange,
    store,
};

use super::{Bet, Logged, previously_logged};

const REQUEST_ID_LENGTH: usize = 32;

#[derive(Deserialize)]
pub struct Input {
    id: String,
    scope: Request,
    exchange: Exchange,
    legs: Vec<Pick>,
}

/// Record one user-confirmed acca from saved quotes and remove its task together.
/// Returns the previous receipt on retry or an error without consuming the task.
pub async fn log(State(app): State<Shared>, Json(input): Json<Input>) -> Result<Json<Logged>> {
    if input.id.len() != REQUEST_ID_LENGTH || !input.id.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::bad("Invalid bet request ID."));
    }
    input.scope.validate()?;
    let task_id = input
        .scope
        .task_id
        .as_deref()
        .ok_or_else(|| Error::bad("Choose an acca to-do."))?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(logged) = previously_logged(&tx, &input.id, Some(task_id), &input.scope.book)? {
        return Ok(Json(logged));
    }
    let (task, acca) = input
        .scope
        .recheck(&app, &tx, input.exchange, &input.legs)?;
    let bet = Bet {
        book: task.book,
        event: task.title.clone(),
        selection: format!("{}-leg acca", input.legs.len()),
        mode: task.mode,
        logged_at: Utc::now(),
        expected_pence: None,
        prices: None,
        exchange: Some(input.exchange.key().into()),
        task_id: Some(task_id.into()),
        club_id: task.club_id,
        archived: false,
        fixture: None,
        offer_id: task.plan.offer_id,
        offer_group: task.offer_group,
        offer_label: task.offer_label,
        task_title: Some(task.title),
        settlement: None,
        hidden_from_overall: false,
        details: BTreeMap::from([("acca".into(), serde_json::to_value(acca)?)]),
    };
    store::put(&tx, "bet", &input.id, &bet)?;
    store::remove(&tx, "task", task_id)?;
    tx.commit()?;
    Ok(Json(Logged {
        expected_pence: None,
        already_logged: false,
        auto_settled: false,
    }))
}
