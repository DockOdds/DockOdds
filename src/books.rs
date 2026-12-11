use std::collections::{BTreeMap, HashSet};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    server::{Error, Result, Shared},
    settings,
    store::{self, Row},
};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Known,
    Prospect,
    Blocked,
    Placeholder,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Book {
    pub name: String,
    #[serde(default)]
    pub feed: String,
    pub status: Status,
    #[serde(default)]
    related_to: Option<String>,
    #[serde(flatten)]
    details: BTreeMap<String, Value>,
}

#[derive(Serialize)]
pub struct Summary {
    pub name: String,
    pub feed: String,
    pub related_to: Option<String>,
    pub saved_category: Category,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Good,
    Gubbed,
    Prospective,
}

impl From<&Status> for Category {
    fn from(status: &Status) -> Self {
        match status {
            Status::Known => Self::Good,
            Status::Blocked => Self::Gubbed,
            Status::Prospect | Status::Placeholder => Self::Prospective,
        }
    }
}

#[derive(Serialize)]
pub struct DirectoryEntry {
    #[serde(flatten)]
    summary: Summary,
    category: Category,
}

pub async fn directory(State(app): State<Shared>) -> Result<Json<Vec<Row<DirectoryEntry>>>> {
    let mut db = app.store.open()?;
    let tx = db.transaction()?;
    let books = store::list::<Book>(&tx, "book")?;
    let blocked = blocked(&books, settings::read(&tx)?.share_linked_blocks);
    let mut rows: Vec<_> = books
        .iter()
        .map(|row| {
            let saved_category = Category::from(&row.value.status);
            let category = if blocked.contains(row.id.as_str()) {
                Category::Gubbed
            } else {
                saved_category
            };
            Row {
                id: row.id.clone(),
                value: DirectoryEntry {
                    summary: Summary {
                        name: row.value.name.clone(),
                        feed: row.value.feed.clone(),
                        related_to: row.value.related_to.clone(),
                        saved_category,
                    },
                    category,
                },
            }
        })
        .collect();
    rows.sort_by_key(|row| row.value.summary.name.to_lowercase());
    Ok(Json(rows))
}

pub fn active(db: &Connection, id: &str) -> Result<Book> {
    if settings::read(db)?.share_linked_blocks {
        let books = store::list::<Book>(db, "book")?;
        if blocked(&books, true).contains(id) {
            return Err(Error::bad("This bookmaker is blocked."));
        }
    }
    let book: Book = store::get(db, "book", id)?
        .ok_or(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))?;
    if book.status == Status::Blocked {
        return Err(Error::bad("This bookmaker is blocked."));
    }
    Ok(book)
}

fn blocked(books: &[Row<Book>], include_linked: bool) -> HashSet<&str> {
    let mut result: HashSet<_> = books
        .iter()
        .filter(|book| book.value.status == Status::Blocked)
        .map(|book| book.id.as_str())
        .collect();
    if !include_linked {
        return result;
    }
    let mut queue: Vec<_> = result.iter().copied().collect();
    while let Some(id) = queue.pop() {
        for row in books {
            let Some(parent) = row.value.related_to.as_deref() else {
                continue;
            };
            let other = if row.id == id {
                parent
            } else if parent == id {
                &row.id
            } else {
                continue;
            };
            if result.insert(other) {
                queue.push(other);
            }
        }
    }
    result
}

pub async fn list(State(app): State<Shared>) -> Result<Json<Vec<Row<Summary>>>> {
    let db = app.store.open()?;
    Ok(Json(
        visible(&db)?
            .into_iter()
            .map(|row| Row {
                id: row.id,
                value: Summary {
                    name: row.value.name,
                    feed: row.value.feed,
                    related_to: row.value.related_to,
                    saved_category: Category::from(&row.value.status),
                },
            })
            .collect(),
    ))
}

pub fn visible(db: &Connection) -> Result<Vec<Row<Book>>> {
    let books = store::list::<Book>(db, "book")?;
    let blocked = blocked(&books, settings::read(db)?.share_linked_blocks);
    let mut visible: Vec<_> = books
        .iter()
        .filter(|row| !blocked.contains(row.id.as_str()))
        .map(|row| Row {
            id: row.id.clone(),
            value: row.value.clone(),
        })
        .collect();
    visible.sort_by_key(|row| row.value.name.to_lowercase());
    Ok(visible)
}

pub fn set_link(db: &Connection, id: &str, related_to: Option<String>) -> Result<()> {
    let mut book = active(db, id)?;
    let mut next = related_to.clone();
    let mut visited = HashSet::from([id.to_owned()]);
    while let Some(parent) = next {
        if !visited.insert(parent.clone()) {
            return Err(Error::bad("That link would create a loop."));
        }
        next = store::get::<Book>(db, "book", &parent)?.and_then(|book| book.related_to);
    }
    book.related_to = related_to;
    store::put(db, "book", id, &book)
}

#[derive(Deserialize)]
pub struct Input {
    name: String,
    feed: String,
    category: Option<Category>,
}

pub async fn add(State(app): State<Shared>, Json(input): Json<Input>) -> Result<StatusCode> {
    save(&app.store, None, input)?;
    Ok(StatusCode::CREATED)
}

pub async fn edit(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(input): Json<Input>,
) -> Result<StatusCode> {
    save(&app.store, Some(&id), input)?;
    Ok(StatusCode::NO_CONTENT)
}

fn save(store: &store::Store, id: Option<&str>, input: Input) -> Result<()> {
    let name = input.name.trim();
    let feed = input.feed.trim().to_ascii_lowercase();
    let identity = identity(name);
    if name.len() > 100 || identity.is_empty() || !valid_feed(&feed) {
        return Err(Error::bad(
            "Enter a bookmaker name and an optional provider feed key.",
        ));
    }
    let mut db = store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists = store::list::<Book>(&tx, "book")?
        .iter()
        .any(|row| Some(row.id.as_str()) != id && identity == self::identity(&row.value.name));
    if exists || (id.is_none() && store::get::<Book>(&tx, "book", &identity)?.is_some()) {
        return Err(Error(
            StatusCode::CONFLICT,
            "This bookmaker is already saved.",
        ));
    }
    let mut book = match id {
        Some(id) => store::get(&tx, "book", id)?
            .ok_or(Error(StatusCode::NOT_FOUND, "Choose a saved bookmaker."))?,
        None => Book {
            name: String::new(),
            feed: String::new(),
            status: Status::Placeholder,
            related_to: None,
            details: BTreeMap::new(),
        },
    };
    book.name = name.into();
    match input.category {
        Some(Category::Good) => book.status = Status::Known,
        Some(Category::Gubbed) => book.status = Status::Blocked,
        Some(Category::Prospective) => book.status = Status::Prospect,
        None if !feed.is_empty() && book.status == Status::Placeholder => {
            book.status = Status::Known
        }
        None => {}
    }
    book.feed = feed;
    store::put(&tx, "book", id.unwrap_or(&identity), &book)?;
    tx.commit()?;
    Ok(())
}

pub fn valid_feed(feed: &str) -> bool {
    feed.len() <= 64
        && feed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub fn identity(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    let brand = [
        " united kingdom",
        " great britain",
        " uk",
        "_uk",
        " (uk)",
        " sportsbook",
    ]
    .iter()
    .find_map(|suffix| lower.strip_suffix(suffix))
    .unwrap_or(&lower);
    brand.chars().filter(char::is_ascii_alphanumeric).collect()
}
