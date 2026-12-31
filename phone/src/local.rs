//! Everything that is on this phone: the photos' tickets, with what is known and decided about each, and what is
//! around them on the map. See docs/local-first.md.
//!
//! `<folder>/pinhole.db`, a SQLite file. Whatever a function here changes is on the disk when it returns.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use pinhole_api::{ObjectId, TicketState};
use pinhole_core::{
    edit::{Export, Published},
    places::{Element, Point, overpass::Area},
    record::{self, Record},
};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Transaction, params};
use serde::{Serialize, de::DeserializeOwned};

use crate::owner::GUEST;

const FILE: &str = "pinhole.db";
/// The steps from an empty file to the newest schema. Never change one that was released, only add more.
const SCHEMA: [&str; 2] = [
    "
CREATE TABLE walks (                -- photos that were added together
  id          TEXT PRIMARY KEY,
  created_at  INTEGER NOT NULL
) STRICT;
CREATE TABLE tickets (
  id        TEXT PRIMARY KEY,
  walk_id   TEXT NOT NULL REFERENCES walks(id),
  record    TEXT NOT NULL CHECK (json_valid(record))   -- see core/src/record.rs
) STRICT;
CREATE TABLE areas (                -- what is around the photos of a walk
  walk_id   TEXT PRIMARY KEY REFERENCES walks(id) ON DELETE CASCADE,
  read_at   INTEGER NOT NULL,
  south REAL NOT NULL, west REAL NOT NULL, north REAL NOT NULL, east REAL NOT NULL,
  area      BLOB NOT NULL           -- JSON, compressed
) STRICT;
CREATE TABLE notes (                -- what else has to be remembered
  name   TEXT PRIMARY KEY,
  value  TEXT NOT NULL
) STRICT;
",
    "
CREATE TABLE changesets (           -- edits on OpenStreetMap that are from here
  osm_id     INTEGER PRIMARY KEY,
  ticket_id  TEXT NOT NULL          -- which may be deleted
) STRICT;
",
];
/// What the server had of an account was taken over. As all notes about an account, it has the account's number on
/// OpenStreetMap behind it. In the file of one mapper, from before there was one library, it had none.
const IMPORTED: &str = "imported";
/// The mapper signed in here for the first time after phones began to keep everything, so nothing of theirs is
/// missing. Only in files from before there was one library.
const NEW_HERE: &str = "new here";
/// The server may have photos of this account that were never here.
const MISSING: &str = "missing";
/// Which edits the server has sent is known.
const KNOWS_CHANGESETS: &str = "knows changesets";
/// Some metres more than what is around a photo, in degrees.
const MARGIN: f64 = 0.02;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("this phone cannot save: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("this phone cannot save: {0}")]
    File(#[from] std::io::Error),
    #[error("this phone cannot save: {0}")]
    Json(#[from] serde_json::Error),
    /// It was opened anew, or everything is being deleted.
    #[error("it is closed")]
    Closed,
    /// The edit is not on its way any more.
    #[error("it is not on its way any more")]
    Over,
    /// A newer version of the app has used it.
    #[error("a newer version of the app has saved this")]
    TooNew,
}

pub type Result<T> = std::result::Result<T, Error>;

/// What one mapper had, before there was one library for the phone.
pub struct Merged<'a> {
    pub from: &'a Local,
    /// Their number on OpenStreetMap, or 0 for what was added without an account.
    pub osm_id: i64,
    /// The tickets about which something is decided that is not carried out yet.
    pub decided: HashSet<String>,
}

/// What is taken in at once.
#[derive(Default)]
struct More {
    walks: Vec<(Walk, Vec<Record>)>,
    areas: Vec<(String, i64, Area)>,
    changesets: Vec<Published>,
    notes: Vec<String>,
    decided: HashSet<String>,
}

fn about(note: &str, osm_id: i64) -> String {
    format!("{note} {osm_id}")
}

/// The number of the account that a note is about.
fn account_in(note: &str, name: &str) -> Option<i64> {
    note.strip_prefix(name)?.strip_prefix(' ')?.parse().ok()
}

fn photo_of(record: &Record) -> Option<&str> {
    record.photos.first().map(|photo| photo.sha256.as_str())
}

/// Whether a ticket is the one to keep of two with the same photo.
fn is_better(new: &Record, known: &Record, decided: &HashSet<String>) -> bool {
    let is_open = |record: &Record| !matches!(record.state, TicketState::Ready | TicketState::Sent);
    let waits = |record: &Record| decided.contains(&record.id);
    // What the mapper has decided about it would get lost.
    if is_open(new) && is_open(known) && waits(new) != waits(known) {
        return waits(new);
    }
    new.is_better_than(known)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    pub id: String,
    pub created_at: i64,
}

struct Inner {
    /// None once it is closed.
    db: Option<Connection>,
    /// The same as in the database, because everything asks for them all the time.
    records: HashMap<String, Record>,
    walks: Vec<Walk>,
    /// The one that was used last. They are large.
    area: Option<(String, i64, Area)>,
}

pub struct Local {
    inner: Mutex<Inner>,
    folder: PathBuf,
    /// Whether an older file was damaged, and is set aside.
    pub was_damaged: bool,
}

/// Why a step was not done.
#[derive(Debug)]
pub enum Trouble {
    /// There is no such ticket.
    Gone,
    Refused(record::Error),
    /// It may work later.
    Failed(Error),
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

fn open(path: &Path) -> Result<Connection> {
    let mut db = Connection::open(path)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    // Otherwise, an empty battery could take back what the app said was saved.
    db.pragma_update(None, "synchronous", "FULL")?;
    db.pragma_update(None, "foreign_keys", true)?;
    let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let steps = (1..).zip(SCHEMA);
    if steps.clone().all(|(n, _)| n < version) && version > 0 {
        return Err(Error::TooNew);
    }
    for (n, step) in steps.filter(|(n, _)| *n > version) {
        let tx = db.transaction()?;
        tx.execute_batch(step)?;
        tx.pragma_update(None, "user_version", n)?;
        tx.commit()?;
    }
    Ok(db)
}

fn is_damage(error: &Error) -> bool {
    let codes = [ErrorCode::NotADatabase, ErrorCode::DatabaseCorrupt];
    match error {
        Error::Database(error) => error
            .sqlite_error_code()
            .is_some_and(|it| codes.contains(&it)),
        Error::Json(_) => true,
        _ => false,
    }
}

fn rows<T: DeserializeOwned>(db: &Connection, sql: &str) -> Result<Vec<T>> {
    let mut query = db.prepare(sql)?;
    let texts = query.query_map([], |row| row.get::<_, String>(0))?;
    let texts: Vec<_> = texts.collect::<rusqlite::Result<_>>()?;
    texts
        .iter()
        .map(|text| Ok(serde_json::from_str(text)?))
        .collect()
}

fn load(db: Connection) -> Result<Inner> {
    let walks = {
        let mut query = db.prepare("SELECT id, created_at FROM walks ORDER BY created_at, id")?;
        let walk = |row: &rusqlite::Row| {
            Ok(Walk {
                id: row.get(0)?,
                created_at: row.get(1)?,
            })
        };
        query
            .query_map([], walk)?
            .collect::<rusqlite::Result<_>>()?
    };
    let records: Vec<Record> = rows(&db, "SELECT record FROM tickets")?;
    let records = records.into_iter();
    Ok(Inner {
        records: records.map(|record| (record.id.clone(), record)).collect(),
        walks,
        area: None,
        db: Some(db),
    })
}

fn put_record(tx: &Transaction, record: &Record) -> Result<()> {
    tx.execute(
        "INSERT INTO tickets (id, walk_id, record) VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET walk_id = excluded.walk_id, record = excluded.record",
        params![record.id, record.walk_id, serde_json::to_string(record)?],
    )?;
    Ok(())
}

fn put_changeset(tx: &Transaction, changeset: i64, ticket_id: &str) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO changesets (osm_id, ticket_id) VALUES (?1, ?2)",
        params![changeset, ticket_id],
    )?;
    Ok(())
}

fn put_walk(tx: &Transaction, walk: &Walk) -> Result<()> {
    tx.execute(
        "INSERT INTO walks (id, created_at) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
        params![walk.id, walk.created_at],
    )?;
    Ok(())
}

fn packed(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut bytes, value)?;
    bytes.flush()?;
    Ok(bytes.finish()?)
}

fn unpacked<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let mut text = Vec::new();
    GzDecoder::new(bytes).read_to_end(&mut text)?;
    Ok(serde_json::from_slice(&text)?)
}

fn put_area(tx: &Transaction, walk_id: &str, read_at: i64, area: &Area) -> Result<()> {
    let least = |of: fn(&Point) -> f64| area.points.iter().map(of).fold(f64::MAX, f64::min);
    let most = |of: fn(&Point) -> f64| area.points.iter().map(of).fold(f64::MIN, f64::max);
    tx.execute(
        "INSERT OR REPLACE INTO areas (walk_id, read_at, south, west, north, east, area)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            walk_id,
            read_at,
            least(|point| point.0) - MARGIN,
            least(|point| point.1) - MARGIN,
            most(|point| point.0) + MARGIN,
            most(|point| point.1) + MARGIN,
            packed(area)?
        ],
    )?;
    Ok(())
}

impl Inner {
    fn db(&mut self) -> Result<&mut Connection> {
        self.db.as_mut().ok_or(Error::Closed)
    }
}

impl Local {
    /// Opens the file in this folder, or creates it. One that is damaged is set aside, because something may
    /// still be found in it.
    pub fn open(folder: &Path) -> Result<Self> {
        fs::create_dir_all(folder)?;
        let path = folder.join(FILE);
        let (inner, was_damaged) = match open(&path).and_then(load) {
            Err(error) if is_damage(&error) => {
                let time = now_ms();
                for end in ["", "-wal", "-shm"] {
                    let old = folder.join(format!("{FILE}{end}"));
                    if old.exists() {
                        fs::rename(&old, folder.join(format!("damaged-{time}-{FILE}{end}")))?;
                    }
                }
                (load(open(&path)?)?, true)
            }
            inner => (inner?, false),
        };
        Ok(Self {
            inner: Mutex::new(inner),
            folder: folder.to_owned(),
            was_damaged,
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Nothing can be changed any more, and nobody else has the file open. What other threads still try
    /// fails.
    pub fn close(&self) {
        self.lock().db = None;
    }

    pub fn is_closed(&self) -> bool {
        self.lock().db.is_none()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn walks(&self) -> Vec<Walk> {
        self.lock().walks.clone()
    }

    /// All tickets, in no order.
    pub fn records(&self) -> Vec<Record> {
        self.lock().records.values().cloned().collect()
    }

    /// What `pick` says about each ticket.
    pub fn each<T>(&self, pick: impl FnMut(&Record) -> Option<T>) -> Vec<T> {
        self.lock().records.values().filter_map(pick).collect()
    }

    pub fn record(&self, id: &str) -> Option<Record> {
        self.lock().records.get(id).cloned()
    }

    /// Adds a new photo. If there is a ticket with the same picture, it returns that instead.
    pub fn add(&self, walk: &Walk, record: Record) -> Result<Option<Record>> {
        let mut inner = self.lock();
        let has_it = |known: &&Record| {
            let mut photos = known.photos.iter();
            photos.any(|photo| record.photos.iter().any(|new| new.sha256 == photo.sha256))
        };
        if let Some(known) = inner.records.values().find(has_it) {
            return Ok(Some(known.clone()));
        }
        let tx = inner.db()?.transaction()?;
        put_walk(&tx, walk)?;
        put_record(&tx, &record)?;
        tx.commit()?;
        if !inner.walks.contains(walk) {
            inner.walks.push(walk.clone());
        }
        inner.records.insert(record.id.clone(), record);
        Ok(None)
    }

    /// Changes a ticket completely or not at all. Returns it as it is then.
    pub fn change<T>(
        &self,
        id: &str,
        step: impl FnOnce(&mut Record) -> record::Result<T>,
    ) -> std::result::Result<(Record, T), Trouble> {
        self.change_among(id, |record, _| step(record))
    }

    /// Writes down that the upload of an edit goes into this changeset. An error if that is not possible any more,
    /// and then nothing may be uploaded.
    pub fn goes_into(&self, ticket_id: &str, edit_id: &str, changeset: i64) -> Result<()> {
        let mut inner = self.lock();
        let mut record = inner.records.get(ticket_id).ok_or(Error::Over)?.clone();
        if !record.goes_into(edit_id, Some(changeset)) {
            return Err(Error::Over);
        }
        let tx = inner.db()?.transaction()?;
        put_record(&tx, &record)?;
        put_changeset(&tx, changeset, ticket_id)?;
        tx.commit()?;
        inner.records.insert(ticket_id.to_owned(), record);
        Ok(())
    }

    /// Remembers which tickets these edits on OpenStreetMap are from.
    pub fn add_changesets(&self, all: &[Published]) -> Result<()> {
        let mut inner = self.lock();
        let tx = inner.db()?.transaction()?;
        for one in all {
            put_changeset(&tx, one.changeset, &one.ticket_id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The ticket that an edit on OpenStreetMap is from.
    pub fn of_changeset(&self, changeset: i64) -> Result<Option<String>> {
        let mut inner = self.lock();
        let sql = "SELECT ticket_id FROM changesets WHERE osm_id = ?1";
        let found = inner.db()?.query_row(sql, [changeset], |row| row.get(0));
        Ok(found.optional()?)
    }

    /// The same for a step that has to know the other tickets of the walk.
    pub fn change_among<T>(
        &self,
        id: &str,
        step: impl FnOnce(&mut Record, &[&Record]) -> record::Result<T>,
    ) -> std::result::Result<(Record, T), Trouble> {
        let mut inner = self.lock();
        let before = inner.records.get(id).ok_or(Trouble::Gone)?;
        let mut record = before.clone();
        let others = inner.records.values();
        let others: Vec<_> = others
            .filter(|other| other.walk_id == before.walk_id && other.id != id)
            .collect();
        let result = step(&mut record, &others).map_err(Trouble::Refused)?;
        if record != *before {
            let tx = inner.db()?.transaction().map_err(Error::from)?;
            put_record(&tx, &record)?;
            tx.commit().map_err(Error::from)?;
            inner.records.insert(id.to_owned(), record.clone());
        }
        Ok((record, result))
    }

    /// Deletes a ticket, and its walk with the last one.
    pub fn remove(&self, id: &str) -> Result<()> {
        let mut inner = self.lock();
        let Some(record) = inner.records.get(id) else {
            return Ok(());
        };
        let walk_id = record.walk_id.clone();
        let others = inner.records.values().filter(|one| one.walk_id == walk_id);
        let is_last = others.count() == 1;
        let tx = inner.db()?.transaction()?;
        tx.execute("DELETE FROM tickets WHERE id = ?1", [id])?;
        if is_last {
            tx.execute("DELETE FROM walks WHERE id = ?1", [&walk_id])?;
        }
        tx.commit()?;
        inner.records.remove(id);
        if is_last {
            inner.walks.retain(|walk| walk.id != walk_id);
        }
        Ok(())
    }

    /// Builds the edits again that older rules made.
    pub fn refresh(&self, now: i64) -> Result<()> {
        let old = self.each(|record| record.clone().refresh(now).then(|| record.id.clone()));
        for id in old {
            let refresh = |record: &mut Record| Ok(record.refresh(now));
            if let Err(Trouble::Failed(error)) = self.change(&id, refresh) {
                return Err(error);
            }
        }
        Ok(())
    }

    /// What is around a walk, and when it was read.
    pub fn area(&self, walk_id: &str) -> Result<Option<(i64, Area)>> {
        let mut inner = self.lock();
        if let Some((known, read_at, area)) = &inner.area
            && known == walk_id
        {
            return Ok(Some((*read_at, area.clone())));
        }
        let found = inner.db()?.query_row(
            "SELECT read_at, area FROM areas WHERE walk_id = ?1",
            [walk_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
        );
        let Some((read_at, bytes)) = found.optional()? else {
            return Ok(None);
        };
        // It can be read again, so nobody has to hear of a damaged one.
        let Ok(area) = unpacked::<Area>(&bytes) else {
            return Ok(None);
        };
        inner.area = Some((walk_id.to_owned(), read_at, area.clone()));
        Ok(Some((read_at, area)))
    }

    /// Takes in what was read around a walk. What was known before stays, unless it is from before `since`.
    pub fn add_area(&self, walk_id: &str, area: Area, since: i64, now: i64) -> Result<()> {
        let known = self.area(walk_id)?;
        let (read_at, area) = match known.filter(|(read_at, _)| *read_at >= since) {
            Some((read_at, mut known)) => {
                known.add(area);
                (read_at, known)
            }
            None => (now, area),
        };
        let mut inner = self.lock();
        if !inner.walks.iter().any(|walk| walk.id == walk_id) {
            return Ok(());
        }
        let tx = inner.db()?.transaction()?;
        put_area(&tx, walk_id, read_at, &area)?;
        tx.commit()?;
        inner.area = Some((walk_id.to_owned(), read_at, area));
        Ok(())
    }

    /// Puts in what has changed on the map, so that the next photo of the same place is compared with it.
    pub fn change_areas(&self, gone: Option<ObjectId>, now: Option<&Element>) -> Result<()> {
        let mut inner = self.lock();
        let near: Vec<(String, i64, Vec<u8>)> = {
            let at = now.map(|now| (now.lat, now.lon));
            let mut query = inner.db()?.prepare(
                "SELECT walk_id, read_at, area FROM areas
                 WHERE ?1 IS NULL OR (?1 BETWEEN south AND north AND ?2 BETWEEN west AND east)",
            )?;
            let at = params![at.map(|at| at.0), at.map(|at| at.1)];
            let row = |row: &rusqlite::Row| Ok((row.get(0)?, row.get(1)?, row.get(2)?));
            query.query_map(at, row)?.collect::<rusqlite::Result<_>>()?
        };
        let tx = inner.db()?.transaction()?;
        for (walk_id, read_at, bytes) in near {
            if let Ok(before) = unpacked::<Area>(&bytes) {
                let mut area = before.clone();
                area.change(gone, now);
                if area != before {
                    put_area(&tx, &walk_id, read_at, &area)?;
                }
            }
        }
        tx.commit()?;
        inner.area = None;
        Ok(())
    }

    /// Deletes what is around walks of which nothing is left to check. It takes the most space, and can be
    /// read again.
    pub fn tidy(&self) -> Result<()> {
        let mut inner = self.lock();
        let is_open =
            |record: &&Record| !matches!(record.state, TicketState::Sent | TicketState::Skipped);
        let open = inner.records.values().filter(is_open);
        let open: HashSet<_> = open.map(|record| record.walk_id.clone()).collect();
        let over: Vec<_> = inner
            .walks
            .iter()
            .filter(|walk| !open.contains(&walk.id))
            .cloned()
            .collect();
        let tx = inner.db()?.transaction()?;
        for walk in &over {
            tx.execute("DELETE FROM areas WHERE walk_id = ?1", [&walk.id])?;
        }
        tx.commit()?;
        inner.area = None;
        Ok(())
    }

    pub fn note(&self, name: &str) -> Result<Option<String>> {
        let found =
            self.lock()
                .db()?
                .query_row("SELECT value FROM notes WHERE name = ?1", [name], |row| {
                    row.get(0)
                });
        Ok(found.optional()?)
    }

    fn set_note(&self, name: &str) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO notes (name, value) VALUES (?1, 'yes')";
        self.lock().db()?.execute(sql, [name])?;
        Ok(())
    }

    fn notes(&self) -> Result<Vec<String>> {
        let mut inner = self.lock();
        let mut query = inner.db()?.prepare("SELECT name FROM notes")?;
        let names = query.query_map([], |row| row.get(0))?;
        Ok(names.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether everything is here that the server had of this account.
    pub fn is_imported(&self, osm_id: i64) -> Result<bool> {
        Ok(self.note(&about(IMPORTED, osm_id))?.is_some())
    }

    /// Whether the server may have photos of this account from before that were never here.
    pub fn may_miss_some(&self, osm_id: i64) -> Result<bool> {
        let is_missing = self.note(&about(MISSING, osm_id))?.is_some();
        Ok(is_missing && !self.is_imported(osm_id)?)
    }

    /// The same for any account that has used this phone.
    pub fn may_miss_any(&self) -> Result<bool> {
        let notes = self.notes()?;
        let mut missing = notes.iter().filter_map(|note| account_in(note, MISSING));
        Ok(missing.any(|osm_id| !notes.contains(&about(IMPORTED, osm_id))))
    }

    pub fn knows_changesets(&self, osm_id: i64) -> Result<bool> {
        Ok(self.note(&about(KNOWS_CHANGESETS, osm_id))?.is_some())
    }

    pub fn set_knows_changesets(&self, osm_id: i64) -> Result<()> {
        self.set_note(&about(KNOWS_CHANGESETS, osm_id))
    }

    /// Takes over everything that the server had of this account, once. Of two tickets with the same photo, the
    /// better one stays.
    pub fn import(&self, mut export: Export, osm_id: i64) -> Result<()> {
        for walk in &mut export.walks {
            walk.tickets
                .iter_mut()
                .for_each(|record| record.is_by(osm_id));
        }
        let walks = export.walks.into_iter().map(|walk| {
            let own = Walk {
                id: walk.id,
                created_at: walk.created_at,
            };
            (own, walk.tickets)
        });
        self.take_in(More {
            walks: walks.collect(),
            notes: vec![about(IMPORTED, osm_id)],
            ..More::default()
        })
    }

    /// Which tickets the edits are from, by the numbers of their changesets.
    fn changesets(&self) -> Result<Vec<Published>> {
        let mut inner = self.lock();
        let mut query = inner
            .db()?
            .prepare("SELECT osm_id, ticket_id FROM changesets")?;
        let row = |row: &rusqlite::Row| {
            Ok(Published {
                changeset: row.get(0)?,
                ticket_id: row.get(1)?,
            })
        };
        Ok(query.query_map([], row)?.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes over everything that one mapper had, all of it or nothing. It can be repeated.
    pub fn merge(
        &self,
        Merged {
            from,
            osm_id,
            decided,
        }: Merged,
    ) -> Result<()> {
        let mut records = from.records();
        if osm_id != GUEST {
            records.iter_mut().for_each(|record| record.is_by(osm_id));
        }
        let mut more = More {
            changesets: from.changesets()?,
            decided,
            ..More::default()
        };
        for walk in from.walks() {
            let own = records.extract_if(.., |record| record.walk_id == walk.id);
            let own: Vec<_> = own.collect();
            if let Some((read_at, area)) = from.area(&walk.id)? {
                more.areas.push((walk.id.clone(), read_at, area));
            }
            more.walks.push((walk, own));
        }
        if osm_id != GUEST {
            let is_known = from.note(IMPORTED)?.is_some();
            if is_known {
                more.notes.push(about(IMPORTED, osm_id));
            } else if from.note(NEW_HERE)?.is_none() {
                more.notes.push(about(MISSING, osm_id));
            }
            if from.note(KNOWS_CHANGESETS)?.is_some() {
                more.notes.push(about(KNOWS_CHANGESETS, osm_id));
            }
        }
        self.take_in(more)
    }

    /// Whether everything is here that the other one has. Where both had the same photo, one ticket is enough.
    pub fn has_all_of(&self, other: &Self) -> Result<bool> {
        let photos = self.each(|record| photo_of(record).map(str::to_owned));
        let photos: HashSet<_> = photos.into_iter().collect();
        let is_here = |record: &Record| {
            self.record(&record.id).is_some()
                || photo_of(record).is_some_and(|photo| photos.contains(photo))
        };
        let is_missing = !other.records().iter().all(is_here);
        let known = self.changesets()?;
        let known: HashSet<_> = known.iter().map(|one| one.changeset).collect();
        let mut changesets = other.changesets()?.into_iter();
        Ok(!is_missing && changesets.all(|one| known.contains(&one.changeset)))
    }

    fn take_in(&self, more: More) -> Result<()> {
        let mut inner = self.lock();
        let known = inner.records.values();
        let known: HashMap<_, _> = known
            .filter_map(|record| Some((photo_of(record)?.to_owned(), record.clone())))
            .collect();
        let (mut new, mut gone) = (Vec::new(), Vec::new());
        // Which ticket is there now instead of another one.
        let mut instead = HashMap::new();
        for record in more.walks.iter().flat_map(|(_, records)| records) {
            let same = photo_of(record).and_then(|photo| known.get(photo));
            let same = same.or_else(|| inner.records.get(&record.id));
            match same {
                // The same start of a photo that is known already.
                Some(known) if !is_better(record, known, &more.decided) => {
                    instead.insert(record.id.clone(), known.id.clone());
                    continue;
                }
                Some(known) if known.id != record.id => {
                    instead.insert(known.id.clone(), record.id.clone());
                    gone.push(known.id.clone());
                }
                _ => {}
            }
            new.push(record.clone());
        }
        let tx = inner.db()?.transaction()?;
        for (walk, _) in &more.walks {
            if new.iter().any(|record| record.walk_id == walk.id) {
                put_walk(&tx, walk)?;
            }
        }
        for id in &gone {
            tx.execute("DELETE FROM tickets WHERE id = ?1", [id])?;
        }
        for record in &new {
            put_record(&tx, record)?;
        }
        for (walk_id, read_at, area) in &more.areas {
            if new.iter().any(|record| record.walk_id == *walk_id) {
                put_area(&tx, walk_id, *read_at, area)?;
            }
        }
        for (old, now) in &instead {
            let sql = "UPDATE changesets SET ticket_id = ?2 WHERE ticket_id = ?1";
            tx.execute(sql, [old, now])?;
        }
        for one in &more.changesets {
            let ticket = instead.get(&one.ticket_id).unwrap_or(&one.ticket_id);
            put_changeset(&tx, one.changeset, ticket)?;
        }
        for note in &more.notes {
            let sql = "INSERT OR REPLACE INTO notes (name, value) VALUES (?1, 'yes')";
            tx.execute(sql, [note])?;
        }
        tx.commit()?;
        for (walk, _) in more.walks {
            let is_used = new.iter().any(|record| record.walk_id == walk.id);
            if is_used && !inner.walks.iter().any(|known| known.id == walk.id) {
                inner.walks.push(walk);
            }
        }
        for id in gone {
            inner.records.remove(&id);
        }
        for record in new {
            inner.records.insert(record.id.clone(), record);
        }
        inner.area = None;
        Ok(())
    }

    /// Deletes everything about all photos. What the server had of these accounts, and of those that it was asked
    /// for before, does not come back.
    pub fn clear(&self, accounts: &[i64]) -> Result<()> {
        let missing = self.notes()?;
        let missing = missing.iter().filter_map(|note| account_in(note, MISSING));
        let all: HashSet<i64> = missing.chain(accounts.iter().copied()).collect();
        let mut inner = self.lock();
        let db = inner.db()?;
        let tx = db.transaction()?;
        tx.execute_batch(
            "DELETE FROM tickets; DELETE FROM areas; DELETE FROM walks; DELETE FROM changesets;",
        )?;
        for osm_id in all {
            let sql = "INSERT OR REPLACE INTO notes (name, value) VALUES (?1, 'yes')";
            tx.execute(sql, [about(IMPORTED, osm_id)])?;
        }
        tx.commit()?;
        // Otherwise, it could still be read in the file.
        db.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        inner.records.clear();
        inner.walks.clear();
        inner.area = None;
        Ok(())
    }
}

/// Unix milliseconds.
pub fn now_ms() -> i64 {
    let since = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use pinhole_api::{Photo, Tags};
    use pinhole_core::{edit::ExportedWalk, record::SentBy};

    use super::*;

    pub(crate) fn record(id: &str, walk_id: &str, sha256: &str) -> Record {
        let photo = Photo {
            id: id.into(),
            sha256: sha256.into(),
            width: 4,
            height: 3,
            captured_local: None,
            captured_offset: None,
            read_by: None,
        };
        let (id, walk_id) = (id.to_owned(), walk_id.to_owned());
        Record::new(id, walk_id, photo, (52.0, 21.0), "q".into(), 1)
    }

    fn walk(id: &str) -> Walk {
        Walk {
            id: id.into(),
            created_at: 5,
        }
    }

    fn area(id: i64) -> Area {
        Area {
            points: vec![(52.0, 21.0)],
            radius: 340,
            as_of: None,
            places: vec![Element {
                object: format!("node/{id}").parse().unwrap(),
                version: 1,
                lat: 52.000_1,
                lon: 21.0,
                tags: Tags::from([("shop".into(), "tea".into())]),
            }],
            houses: None,
        }
    }

    #[test]
    fn everything_is_there_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let local = Local::open(folder.path()).unwrap();
        assert_eq!(local.add(&walk("w"), record("a", "w", "1")).unwrap(), None);
        let again = local.add(&walk("v"), record("b", "v", "1")).unwrap();
        assert_eq!(again.unwrap().id, "a", "it is the same picture");
        local.add_area("w", area(7), 0, 10).unwrap();
        let skipped = local.change("a", |record| record.skip(2)).unwrap().0;
        let refused = local.change("a", |record| record.skip(3));
        assert!(matches!(refused, Err(Trouble::Refused(_))));
        assert!(matches!(local.change("x", |_| Ok(())), Err(Trouble::Gone)));

        let local = Local::open(folder.path()).unwrap();
        assert_eq!(
            (local.records(), local.walks()),
            (vec![skipped], vec![walk("w")])
        );
        assert_eq!(local.area("w").unwrap(), Some((10, area(7))));
        // What was read later is added, and an old one is replaced.
        local.add_area("w", area(8), 5, 11).unwrap();
        assert_eq!(local.area("w").unwrap().unwrap().1.places.len(), 2);
        local.add_area("w", area(9), 20, 21).unwrap();
        assert_eq!(local.area("w").unwrap(), Some((21, area(9))));
        let mut other = area(9).places.remove(0);
        other.version = 2;
        let gone = Some(area(9).places[0].object);
        local.change_areas(None, Some(&other)).unwrap();
        assert_eq!(local.area("w").unwrap().unwrap().1.places[0].version, 2);
        local.change_areas(gone, None).unwrap();
        assert_eq!(local.area("w").unwrap().unwrap().1.places.len(), 0);
        local.tidy().unwrap();
        assert_eq!(local.area("w").unwrap(), None, "nothing is left to check");
        local.remove("a").unwrap();
        assert!(local.walks().is_empty() && local.records().is_empty());
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_a_newer_one_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(FILE), vec![7; 5000]).unwrap();
        let local = Local::open(folder.path()).unwrap();
        assert!(local.was_damaged && local.records().is_empty());
        drop(local);
        let names = fs::read_dir(folder.path()).unwrap();
        let names = names.map(|file| file.unwrap().file_name().into_string().unwrap());
        assert_eq!(names.filter(|name| name.starts_with("damaged-")).count(), 1);
        assert!(!Local::open(folder.path()).unwrap().was_damaged);

        let db = Connection::open(folder.path().join(FILE)).unwrap();
        db.pragma_update(None, "user_version", 99).unwrap();
        drop(db);
        assert!(matches!(Local::open(folder.path()), Err(Error::TooNew)));
    }

    /// What version 0.2 left: another schema, and an edit that says nothing about who sends it.
    #[test]
    fn a_file_from_before_phones_published_themselves_is_understood() {
        let folder = tempfile::tempdir().unwrap();
        let mut old = record("a", "w", "1");
        old.state = TicketState::Ready;
        let mut old = serde_json::to_value(old).unwrap();
        let payload = serde_json::json!({ "format": 1, "object": "node/5", "version": 1, "location": null,
                                          "changes": [] });
        old["sending"] = serde_json::json!({ "id": "e", "payload": payload });
        let db = Connection::open(folder.path().join(FILE)).unwrap();
        db.execute_batch(SCHEMA[0]).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        db.execute("INSERT INTO walks VALUES ('w', 5)", []).unwrap();
        let sql = "INSERT INTO tickets VALUES ('a', 'w', ?1)";
        db.execute(sql, [old.to_string()]).unwrap();
        drop(db);

        let local = Local::open(folder.path()).unwrap();
        assert!(!local.was_damaged);
        let record = local.record("a").unwrap();
        let sending = record.on_its_way().unwrap();
        assert_eq!((sending.by, sending.changeset), (SentBy::Server, None));
        // Only for the edit that it is about, and only while that is on its way.
        assert!(local.goes_into("a", "another", 7).is_err());
        local.goes_into("a", "e", 7).unwrap();
        local
            .change("a", |record| {
                record.sent(None, 9);
                Ok(())
            })
            .unwrap();
        assert!(local.goes_into("a", "e", 8).is_err());
        let local = Local::open(folder.path()).unwrap();
        assert_eq!(local.of_changeset(7).unwrap().as_deref(), Some("a"));
        assert_eq!(local.of_changeset(8).unwrap(), None);
    }

    fn merge(into: &Local, from: &Local, osm_id: i64, decided: &[&str]) {
        let decided = decided.iter().map(|id| (*id).to_owned()).collect();
        into.merge(Merged {
            from,
            osm_id,
            decided,
        })
        .unwrap();
        assert!(into.has_all_of(from).unwrap());
    }

    fn ids(local: &Local) -> Vec<String> {
        let mut ids = local.each(|record| Some(record.id.clone()));
        ids.sort();
        ids
    }

    /// The files of some mappers, each with a photo "1" and a photo "2".
    fn files<const N: usize>(names: [&str; N]) -> (Vec<tempfile::TempDir>, [Local; N]) {
        let folders: Vec<_> = names.iter().map(|_| tempfile::tempdir().unwrap()).collect();
        let mut folder = folders.iter();
        let all = names.map(|name| {
            let local = Local::open(folder.next().unwrap().path()).unwrap();
            for n in ["1", "2"] {
                let record = record(&format!("{name}-{n}"), name, n);
                local.add(&walk(name), record).unwrap();
            }
            local
        });
        (folders, all)
    }

    /// The mapper has published it, and it is on its way.
    fn ready(record: &mut Record, by: SentBy, changeset: Option<i64>) {
        let payload = serde_json::json!({ "format": 1, "object": "node/5", "version": 1, "location": null,
                                          "changes": [] });
        record.state = TicketState::Ready;
        record.sending = Some(record::Sending {
            id: format!("edit of {}", record.id),
            payload: serde_json::from_value(payload).unwrap(),
            by,
            author: None,
            changeset,
        });
    }

    #[test]
    fn of_two_tickets_with_the_same_photo_the_better_one_stays() {
        let (_folders, [mine, guest]) = files(["mine", "guest"]);
        // The mapper has done something with one of each.
        mine.change("mine-1", |r| r.skip(9)).unwrap();
        mine.change("mine-1", |r| r.reopen(9)).unwrap();
        guest.change("guest-2", |r| r.skip(9)).unwrap();
        guest.add_area("guest", area(1), 0, 1).unwrap();
        for _ in 0..2 {
            merge(&mine, &guest, GUEST, &[]);
            assert_eq!(ids(&mine), ["guest-2", "mine-1"]);
        }
        assert_eq!(mine.walks().len(), 2);
        assert!(mine.area("guest").unwrap().is_some());
        assert!(!mine.is_imported(7).unwrap() && !mine.may_miss_any().unwrap());

        let mut sent = record("server-1", "server", "1");
        ready(&mut sent, SentBy::Server, None);
        sent.sent(None, 1);
        let export = Export {
            walks: vec![ExportedWalk {
                id: "server".into(),
                created_at: 1,
                tickets: vec![sent, record("server-2", "server", "2")],
            }],
        };
        mine.import(export, 7).unwrap();
        assert_eq!(ids(&mine), ["guest-2", "server-1"]);
        assert!(mine.is_imported(7).unwrap() && !mine.is_imported(8).unwrap());
        let sending = mine.record("server-1").unwrap().sending.unwrap();
        assert_eq!(sending.author, Some(7));
    }

    #[test]
    fn what_may_be_on_the_map_already_wins_and_keeps_its_author() {
        let (_folders, [all, anna, tom]) = files(["all", "anna", "tom"]);
        let publish = |local: &Local, id: &str, by, changeset| {
            let step = |record: &mut Record| {
                ready(record, by, changeset);
                Ok(())
            };
            local.change(id, step).unwrap();
        };
        publish(&anna, "anna-1", SentBy::Phone, None);
        publish(&anna, "anna-2", SentBy::Phone, None);
        publish(&tom, "tom-1", SentBy::Phone, Some(70));
        anna.goes_into("anna-2", "edit of anna-2", 71).unwrap();
        publish(&tom, "tom-2", SentBy::Server, None);
        for _ in 0..2 {
            merge(&all, &anna, 7, &[]);
            merge(&all, &tom, 8, &[]);
        }
        assert_eq!(ids(&all), ["anna-2", "tom-1"]);
        let author = |id| all.record(id).unwrap().sending.unwrap().author;
        assert_eq!((author("anna-2"), author("tom-1")), (Some(7), Some(8)));
        assert_eq!(all.of_changeset(71).unwrap().as_deref(), Some("anna-2"));

        // An edit that is on the map stays known by the photo that is left.
        let (_folders, [all, anna]) = files(["all", "anna"]);
        anna.goes_into("anna-1", "x", 1).unwrap_err();
        let one = Published {
            changeset: 72,
            ticket_id: "anna-1".into(),
        };
        anna.add_changesets(&[one]).unwrap();
        all.change("all-1", |r| r.skip(9)).unwrap();
        merge(&all, &anna, 7, &[]);
        assert_eq!(all.of_changeset(72).unwrap().as_deref(), Some("all-1"));
    }

    #[test]
    fn a_ticket_with_a_decision_that_waits_stays() {
        let (_folders, [all, anna]) = files(["all", "anna"]);
        all.change("all-1", |r| r.skip(9)).unwrap();
        merge(&all, &anna, 7, &["anna-1", "all-2"]);
        assert_eq!(ids(&all), ["all-2", "anna-1"]);
    }

    #[test]
    fn what_the_server_had_is_remembered_for_each_account() {
        let (_folders, [all, imported, new, old]) = files(["all", "a", "b", "c"]);
        imported.set_note(IMPORTED).unwrap();
        imported.set_note(KNOWS_CHANGESETS).unwrap();
        new.set_note(NEW_HERE).unwrap();
        for (local, osm_id) in [(&imported, 1), (&new, 2), (&old, 3)] {
            merge(&all, local, osm_id, &[]);
        }
        let missing = |osm_id| all.may_miss_some(osm_id).unwrap();
        assert_eq!([1, 2, 3, 4].map(missing), [false, false, true, false]);
        assert!(all.may_miss_any().unwrap() && all.is_imported(1).unwrap());
        assert!(all.knows_changesets(1).unwrap() && !all.knows_changesets(3).unwrap());

        // Once everything is deleted, none of it comes back.
        all.clear(&[4]).unwrap();
        assert!(all.records().is_empty() && all.walks().is_empty());
        assert!([1, 3, 4].iter().all(|id| all.is_imported(*id).unwrap()));
        assert!(!all.may_miss_any().unwrap());
    }
}
