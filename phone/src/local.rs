//! Everything that a mapper has on this phone: their photos' tickets, with what is known and decided about
//! each, and what is around them on the map. See docs/local-first.md.
//!
//! `<folder>/pinhole.db`, a SQLite file for each owner. Whatever a function here changes is on the disk when
//! it returns.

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
/// What the server had was taken over.
const IMPORTED: &str = "imported";
/// The mapper signed in here for the first time after phones began to keep everything, so nothing of theirs is
/// missing.
const NEW_HERE: &str = "new here";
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
    /// Someone else uses the app now.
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

    pub fn is_imported(&self) -> Result<bool> {
        Ok(self.note(IMPORTED)?.is_some())
    }

    pub fn set_new_here(&self) -> Result<()> {
        self.set_note(NEW_HERE)
    }

    /// Whether the server may have photos of theirs from before that are not here.
    pub fn may_miss_some(&self) -> Result<bool> {
        Ok(!self.is_imported()? && self.note(NEW_HERE)?.is_none())
    }

    pub fn knows_changesets(&self) -> Result<bool> {
        Ok(self.note(KNOWS_CHANGESETS)?.is_some())
    }

    pub fn set_knows_changesets(&self) -> Result<()> {
        self.set_note(KNOWS_CHANGESETS)
    }

    /// Takes over everything that the server had, once. Of two tickets with the same photo, the better one
    /// stays.
    pub fn import(&self, export: Export) -> Result<()> {
        let walks = export.walks.into_iter().map(|walk| {
            let own = Walk {
                id: walk.id,
                created_at: walk.created_at,
            };
            (own, walk.tickets)
        });
        self.take_in(walks.collect(), Vec::new(), true)
    }

    /// Takes over everything from the file of someone else, who is the same mapper now.
    pub fn take_over(&self, other: &Self) -> Result<()> {
        let mut records = other.records();
        let mut walks = Vec::new();
        let mut areas = Vec::new();
        for walk in other.walks() {
            let own = records.extract_if(.., |record| record.walk_id == walk.id);
            let own: Vec<_> = own.collect();
            if let Some((read_at, area)) = other.area(&walk.id)? {
                areas.push((walk.id.clone(), read_at, area));
            }
            walks.push((walk, own));
        }
        self.take_in(walks, areas, false)
    }

    fn take_in(
        &self,
        walks: Vec<(Walk, Vec<Record>)>,
        areas: Vec<(String, i64, Area)>,
        is_import: bool,
    ) -> Result<()> {
        let mut inner = self.lock();
        let hash = |record: &Record| record.photos.first().map(|photo| photo.sha256.clone());
        let known = inner.records.values();
        let known: HashMap<_, _> = known
            .filter_map(|record| Some((hash(record)?, record.clone())))
            .collect();
        let (mut new, mut gone) = (Vec::new(), Vec::new());
        for record in walks.iter().flat_map(|(_, records)| records) {
            let same = hash(record).and_then(|hash| known.get(&hash));
            let same = same.or_else(|| inner.records.get(&record.id));
            match same {
                // The same start of a photo that is known already.
                Some(known) if !record.is_better_than(known) => continue,
                Some(known) if known.id != record.id => gone.push(known.id.clone()),
                _ => {}
            }
            new.push(record.clone());
        }
        let tx = inner.db()?.transaction()?;
        for (walk, _) in &walks {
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
        for (walk_id, read_at, area) in &areas {
            if new.iter().any(|record| record.walk_id == *walk_id) {
                put_area(&tx, walk_id, *read_at, area)?;
            }
        }
        if is_import {
            tx.execute(
                "INSERT OR REPLACE INTO notes (name, value) VALUES (?1, 'yes')",
                [IMPORTED],
            )?;
        }
        tx.commit()?;
        for (walk, _) in walks {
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

    #[test]
    fn of_two_tickets_with_the_same_photo_the_better_one_stays() {
        let (mine, guest) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (mine, guest) = (
            Local::open(mine.path()).unwrap(),
            Local::open(guest.path()).unwrap(),
        );
        for (local, id) in [(&mine, "mine"), (&guest, "guest")] {
            for n in ["1", "2"] {
                let record = record(&format!("{id}-{n}"), id, n);
                local.add(&walk(id), record).unwrap();
            }
        }
        // The mapper has done something with one of each.
        mine.change("mine-1", |r| r.skip(9)).unwrap();
        mine.change("mine-1", |r| r.reopen(9)).unwrap();
        guest.change("guest-2", |r| r.skip(9)).unwrap();
        guest.add_area("guest", area(1), 0, 1).unwrap();
        for _ in 0..2 {
            mine.take_over(&guest).unwrap();
            let mut ids = mine.each(|record| Some(record.id.clone()));
            ids.sort();
            assert_eq!(ids, ["guest-2", "mine-1"]);
        }
        assert_eq!(mine.walks().len(), 2);
        assert!(mine.area("guest").unwrap().is_some());
        assert!(!mine.is_imported().unwrap());

        let mut sent = record("server-1", "server", "1");
        sent.state = TicketState::Sent;
        let export = Export {
            walks: vec![ExportedWalk {
                id: "server".into(),
                created_at: 1,
                tickets: vec![sent, record("server-2", "server", "2")],
            }],
        };
        mine.import(export).unwrap();
        let mut ids = mine.each(|record| Some(record.id.clone()));
        ids.sort();
        assert_eq!(ids, ["guest-2", "server-1"]);
        assert!(mine.is_imported().unwrap());
    }
}
