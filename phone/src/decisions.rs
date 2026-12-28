//! What the mapper decided and the server has not confirmed yet, as files, so that closing the app
//! loses nothing.
//!
//! `<folder>/<order>_<ticket ID>_<ID>.json`. A decision counts as saved once its file is there. Each
//! mapper has a folder of their own.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use osm_companion_api::{Change, Ticket, TicketPlace};
use osm_companion_rules::review::{Known, is_near};
use serde::{Deserialize, Serialize};

use crate::{server::Act, session};

/// One decision. An update of the app must still be able to read what an older one saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decided {
    /// Stays the same however often it is sent, so that the server carries it out only once.
    pub id: String,
    /// Who decided it, by their number on OpenStreetMap. It is never sent for anyone else.
    pub osm_id: i64,
    /// Those with a smaller number come first.
    pub order: u64,
    pub walk_id: String,
    pub ticket_id: String,
    /// What the mapper saw.
    pub revision: i64,
    /// The decision about the same ticket that this one builds on, if the server had not confirmed
    /// that one yet. If it is refused, so is this one.
    pub after: Option<String>,
    /// What the screen showed, if that was the phone's own result of the decisions before. Unless the
    /// server comes to the same, this one is not sent. Apps before this check did not save it.
    #[serde(default)]
    pub seen: Option<Seen>,
    /// For an answer about the place: what the phone knew about it, to show the result again after a
    /// restart.
    #[serde(default)]
    pub known: Option<Known>,
    pub act: Act,
}

/// What would be sent for a ticket, and what the mapper has decided about it so far.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    pub place: Option<TicketPlace>,
    pub changes: Vec<Change>,
}

impl Seen {
    pub fn of(ticket: &Ticket) -> Self {
        Self {
            place: ticket.place.clone(),
            changes: ticket.changes.clone(),
        }
    }

    /// Whether the mapper would see the same. Another way to show the same opening hours is no
    /// difference.
    pub fn is_like(&self, ticket: &Ticket) -> bool {
        let same_place = match (&self.place, &ticket.place) {
            (Some(a), Some(b)) => {
                let what = |place: &TicketPlace| {
                    let old = place.replaces.clone();
                    (place.answer, place.object, place.kind.clone(), old)
                };
                what(a) == what(b) && a.tags == b.tags && is_near(a.location, b.location)
            }
            (None, None) => true,
            _ => false,
        };
        let plain = |changes: &[Change]| -> Vec<Change> {
            let changes = changes.iter().cloned();
            let plain = changes.map(|change| Change {
                old_hours: None,
                new_hours: None,
                ..change
            });
            plain.collect()
        };
        same_place && plain(&self.changes) == plain(&ticket.changes)
    }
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

/// The latest revision of tickets that this phone changed, next to the decisions.
const REVISIONS: &str = "revisions";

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
        for path in &files {
            // If the phone cannot read it now, it may be able to later.
            let decided = serde_json::from_slice::<Decided>(&fs::read(path)?).ok();
            let ticket_id = ticket_of(path);
            let is_right = |one: &Decided| one.osm_id == self.osm_id && one.ticket_id == ticket_id;
            match decided.filter(is_right) {
                Some(decided) => waiting.push(decided),
                None => {
                    broken.insert(ticket_id);
                }
            }
        }
        for ticket_id in &broken {
            self.remove_all(ticket_id)?;
        }
        waiting.retain(|decided| !broken.contains(&decided.ticket_id));
        let lost = files.len() - waiting.len();
        Ok((waiting, lost))
    }

    /// The revisions of tickets about which something is still waiting.
    pub fn revisions(&self, waiting: &[Decided]) -> HashMap<String, i64> {
        let known = fs::read(self.folder.join(REVISIONS)).ok();
        let known = known.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let mut known: HashMap<String, i64> = known.unwrap_or_default();
        known.retain(|id, _| waiting.iter().any(|decided| decided.ticket_id == *id));
        known
    }

    pub fn save_revisions(&self, revisions: &HashMap<String, i64>) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        write(
            &self.folder.join(REVISIONS),
            &serde_json::to_vec(revisions)?,
        )
    }
}

fn ticket_of(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    name.split('_').nth(1).unwrap_or_default().to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use osm_companion_api::{Decide, Decision};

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
            seen: None,
            known: None,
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
        let revisions = HashMap::from([("a".to_owned(), 4), ("gone".to_owned(), 5)]);
        decisions.save_revisions(&revisions).unwrap();

        // Nothing is only in memory, and nobody else finds it.
        let decisions = Decisions::new(files.path(), 7);
        let (waiting, lost) = decisions.waiting().unwrap();
        assert_eq!((&waiting[..], lost), (&all[..], 0));
        let known = decisions.revisions(&waiting);
        assert_eq!(known, HashMap::from([("a".to_owned(), 4)]));
        let others = Decisions::new(files.path(), 8);
        assert_eq!(others.waiting().unwrap(), (vec![], 0));

        for _ in 0..2 {
            decisions.remove(&all[1]).unwrap();
        }
        decisions.remove_all("b").unwrap();
        assert_eq!(decisions.waiting().unwrap(), (vec![], 0));
    }

    #[test]
    fn what_an_older_app_saved_is_understood() {
        let old = r#"{"id":"i","osm_id":7,"order":1,"walk_id":"w","ticket_id":"t","revision":3,
                      "after":"h","act":"Done"}"#;
        let old: Decided = serde_json::from_str(old).unwrap();
        assert_eq!((old.act, old.seen, old.known), (Act::Done, None, None));
    }

    #[test]
    fn only_what_matters_makes_a_difference() {
        use osm_companion_api::PlaceAnswer::Same;
        let hours = crate::review::tests::change("opening_hours", Some("24/7"), Decision::Pending);
        let ticket = crate::review::tests::answered("t", Same, vec![hours]);
        let seen = Seen::of(&ticket);
        let with = |change: &dyn Fn(&mut Ticket)| {
            let mut other = ticket.clone();
            change(&mut other);
            seen.is_like(&other)
        };
        assert!(with(
            &|it| (it.revision, it.changes[0].new_hours) = (9, Some(vec![]))
        ));
        assert!(!with(&|it| it.changes[0].value = Some("Mo off".into())));
        assert!(!with(&|it| it.changes[0].issues.push("unsure".into())));
        assert!(!with(&|it| it.changes.clear()));
        assert!(!with(&|it| it.place = None));
        assert!(!with(&|it| it.place.as_mut().unwrap().tags.clear()));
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
        // A file that was cut off never counted.
        fs::write(decisions.folder.join("0000000004_b_x.partial"), "{").unwrap();
        let (waiting, lost) = decisions.waiting().unwrap();
        assert_eq!((waiting.len(), lost), (1, 2));
        assert_eq!(waiting[0].ticket_id, "b");
        assert_eq!(decisions.waiting().unwrap(), (waiting, 0));
    }
}
