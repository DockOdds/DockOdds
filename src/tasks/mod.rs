mod requirements;

pub use requirements::{Filters, Plan};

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
    calculator::Mode,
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
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub plan: Plan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub club_id: Option<String>,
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

impl Details {
    fn load(db: &Connection, task: Task) -> Result<Self> {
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

    pub fn require_single(&self) -> Result<()> {
        if self.task.format != Format::Single || self.task.mode == Mode::Manual {
            return Err(Error::bad("This to-do requires a different bet format."));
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
        self.task.plan.validate()
    }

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
        !text.split(|ch: char| !ch.is_alphanumeric()).any(|word| {
            matches!(
                word,
                "acca" | "accas" | "accumulator" | "accumulators" | "betbuilder"
            )
        }) && !["bet builder", "each way", "horse racing"]
            .iter()
            .any(|term| text.contains(term))
    }
}

pub fn find(db: &Connection, id: &str) -> Result<Details> {
    let task = store::get(db, "task", id)?.ok_or(Error(
        StatusCode::NOT_FOUND,
        "This to-do was already logged or removed.",
    ))?;
    Details::load(db, task)
}

pub async fn list(State(app): State<Shared>) -> Result<Json<Vec<Row<Details>>>> {
    let db = app.store.open()?;
    let mut tasks = store::list::<Task>(&db, "task")?
        .into_iter()
        .map(|row| {
            Ok(Row {
                id: row.id,
                value: Details::load(&db, row.value)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    tasks.sort_by_key(|row| row.value.deadline().unwrap_or(NaiveDate::MAX));
    Ok(Json(tasks))
}

#[derive(Deserialize)]
pub struct Input {
    book: String,
    title: String,
    mode: Mode,
    stake: Option<f64>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    plan: Plan,
}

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
    let task = Task {
        book: input.book,
        title: title.into(),
        mode: input.mode,
        stake: input.stake,
        plan: input.plan,
        note: input.note,
        format: Format::Single,
        club_id: None,
    };
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    books::active(&tx, &task.book)?;
    let details = Details::load(&tx, task)?;
    details.require_single()?;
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

pub async fn remove(State(app): State<Shared>, Path(id): Path<String>) -> Result<StatusCode> {
    store::remove(&app.store.open()?, "task", &id)?;
    Ok(StatusCode::NO_CONTENT)
}
