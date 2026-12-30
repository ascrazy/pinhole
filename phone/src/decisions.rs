//! What the mapper decided and is not in the database yet, as files, so that closing the app loses nothing. A
//! tap must never wait for the database, and "Publish" waits here until it cannot be taken back any more.
//!
//! `<folder>/<order>_<ticket ID>_<ID>.json`. A decision counts as saved once its file is there. Each
//! mapper has a folder of their own.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use pinhole_api::{AnswerPlace, Decide};
use serde::{Deserialize, Serialize};

use crate::{owner::GUEST, session};

/// Something the mapper decided about a ticket. `expected_revision` in them is not used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Act {
    Place(AnswerPlace),
    Decide(Decide),
    /// Makes the finished edit, which is then sent to OpenStreetMap.
    Done,
    Skip,
    Reopen,
    /// Deletes the photo from Pinhole.
    Remove,
}

/// One decision. An update of the app must still be able to read what an older one saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decided {
    /// Stays the same however often it is tried, so that it is carried out only once.
    pub id: String,
    /// Who decided it, by their number on OpenStreetMap, or 0 for someone without an account. It never counts
    /// for anyone else.
    pub osm_id: i64,
    /// Those with a smaller number come first.
    pub order: u64,
    pub walk_id: String,
    pub ticket_id: String,
    /// What the mapper saw.
    pub revision: i64,
    /// The decision about the same ticket that this one builds on, if that one was not carried out yet. If it is
    /// refused, so is this one.
    pub after: Option<String>,
    pub act: Act,
}

impl Decided {
    fn file(&self) -> String {
        format!("{:010}_{}_{}.json", self.order, self.ticket_id, self.id)
    }
}

/// The folder with the decisions of one mapper.
pub struct Decisions {
    folder: PathBuf,
    osm_id: i64,
}

/// Writes a file so that it is either complete or not there, also after the battery ran out.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = File::create(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&partial, path)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl Decisions {
    pub fn new(files: &Path, osm_id: i64) -> Self {
        let folder = files.join(session::folder(osm_id)).join("decisions");
        Self { folder, osm_id }
    }

    fn sync(&self) -> io::Result<()> {
        File::open(&self.folder)?.sync_all()
    }

    pub fn save(&self, decided: &Decided) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        let bytes = serde_json::to_vec(decided)?;
        write(&self.folder.join(decided.file()), &bytes)?;
        self.sync()
    }

    pub fn remove(&self, decided: &Decided) -> io::Result<()> {
        remove(&self.folder.join(decided.file()))?;
        if self.folder.exists() {
            self.sync()?;
        }
        Ok(())
    }

    /// Removes all decisions about a ticket. The last one goes first, so that none is ever left
    /// without those that it builds on.
    pub fn remove_all(&self, ticket_id: &str) -> io::Result<()> {
        let files = self.files()?;
        let about = |path: &&PathBuf| ticket_of(path) == ticket_id;
        for path in files.iter().filter(about).rev() {
            remove(path)?;
            self.sync()?;
        }
        Ok(())
    }

    /// Deletes everything, together with the account.
    pub fn delete(&self) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "there may be none, and the account is gone anyway"
        )]
        let _ = fs::remove_dir_all(&self.folder);
    }

    /// In the order in which they were made.
    fn files(&self) -> io::Result<Vec<PathBuf>> {
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let mut files = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|end| end == "json") {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }

    /// What is not confirmed yet, and how many decisions could not be understood. Without one of them,
    /// the later ones about its ticket could mean something else, so all of those are given up.
    pub fn waiting(&self) -> io::Result<(Vec<Decided>, usize)> {
        let (mut waiting, mut broken) = (Vec::new(), HashSet::new());
        let files = self.files()?;
        let mut gone = 0;
        for path in &files {
            // If the phone cannot read it now, it may be able to later.
            let bytes = match fs::read(path) {
                // It was carried out or taken back a moment ago.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    gone += 1;
                    continue;
                }
                bytes => bytes?,
            };
            let decided = serde_json::from_slice::<Decided>(&bytes).ok();
            let ticket_id = ticket_of(path);
            // What was decided before signing in moved here.
            let is_right = |one: &Decided| {
                [self.osm_id, GUEST].contains(&one.osm_id) && one.ticket_id == ticket_id
            };
            match decided.filter(is_right) {
                Some(decided) => waiting.push(Decided {
                    osm_id: self.osm_id,
                    ..decided
                }),
                None => {
                    broken.insert(ticket_id);
                }
            }
        }
        for ticket_id in &broken {
            self.remove_all(ticket_id)?;
        }
        waiting.retain(|decided| !broken.contains(&decided.ticket_id));
        let lost = files.len() - waiting.len() - gone;
        Ok((waiting, lost))
    }
}

fn ticket_of(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    name.split('_').nth(1).unwrap_or_default().to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use pinhole_api::Decision;

    use super::*;

    fn decided(order: u64, ticket_id: &str, act: Act) -> Decided {
        Decided {
            id: format!("id-{order}"),
            osm_id: 7,
            order,
            walk_id: "w".into(),
            ticket_id: ticket_id.into(),
            revision: 3,
            after: None,
            act,
        }
    }

    #[test]
    fn decisions_wait_in_order_until_removed() {
        let files = tempfile::tempdir().unwrap();
        let decisions = Decisions::new(files.path(), 7);
        assert_eq!(decisions.waiting().unwrap(), (vec![], 0));
        let decide = Act::Decide(Decide {
            expected_revision: 0,
            key: "name".into(),
            decision: Decision::Accepted,
            value: Some("Żaba".into()),
        });
        let all = [
            decided(9, "b", decide),
            decided(10, "a", Act::Skip),
            decided(11, "b", Act::Done),
        ];
        for one in all.iter().rev() {
            decisions.save(one).unwrap();
        }

        // Nothing is only in memory, and nobody else finds it.
        let decisions = Decisions::new(files.path(), 7);
        let (waiting, lost) = decisions.waiting().unwrap();
        assert_eq!((&waiting[..], lost), (&all[..], 0));
        let others = Decisions::new(files.path(), 8);
        assert_eq!(others.waiting().unwrap(), (vec![], 0));

        for _ in 0..2 {
            decisions.remove(&all[1]).unwrap();
        }
        decisions.remove_all("b").unwrap();
        assert_eq!(decisions.waiting().unwrap(), (vec![], 0));
    }

    #[test]
    fn nothing_is_sent_that_builds_on_a_broken_file() {
        let files = tempfile::tempdir().unwrap();
        let decisions = Decisions::new(files.path(), 7);
        let broken = decided(1, "a", Act::Skip);
        for one in [
            &broken,
            &decided(2, "b", Act::Skip),
            &decided(3, "a", Act::Done),
        ] {
            decisions.save(one).unwrap();
        }
        fs::write(decisions.folder.join(broken.file()), "{").unwrap();
        // What an older version of the app saved, and nobody can carry out any more, counts as well.
        let old = decided(5, "c", Act::Skip);
        let text = serde_json::to_string(&old).unwrap();
        let text = text.replace(
            r#""Skip""#,
            r#"{"Locate":{"expected_revision":0,"location":{"lat":1.0,"lon":2.0}}}"#,
        );
        fs::write(decisions.folder.join(old.file()), text).unwrap();
        // A file that was cut off never counted.
        fs::write(decisions.folder.join("0000000004_b_x.partial"), "{").unwrap();
        let (waiting, lost) = decisions.waiting().unwrap();
        assert_eq!((waiting.len(), lost), (1, 3));
        assert_eq!(waiting[0].ticket_id, "b");
        assert_eq!(decisions.waiting().unwrap(), (waiting, 0));
    }
}
