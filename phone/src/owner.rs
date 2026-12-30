//! Whose photos and places are on the screen: a mapper's, or those of someone who has not signed in. See
//! docs/local-first.md.
//!
//! That is not the same as being signed in. A session can end by itself, and then everything is still there.

use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

use crate::{
    ai::Choice,
    cache,
    local::{self, Local},
    session,
};

/// Whoever uses the app without an account. OpenStreetMap has nobody with this number.
pub const GUEST: i64 = 0;
/// What is only there until something else is, so it need not be moved.
const FOLDERS: [&str; 4] = ["photos", "outbox", "decisions", "answers"];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    /// Their number on OpenStreetMap, or [`GUEST`].
    pub osm_id: i64,
    pub name: String,
}

impl Owner {
    fn file(files: &Path) -> std::path::PathBuf {
        files.join("owner.json")
    }

    /// The last one, or a guest.
    pub fn load(files: &Path) -> Self {
        let saved = fs::read(Self::file(files)).ok();
        let owner = saved.and_then(|saved| serde_json::from_slice(&saved).ok());
        owner.unwrap_or_default()
    }

    pub fn save(&self, files: &Path) {
        cache::write_json(&Self::file(files), self);
    }

    pub fn is_guest(&self) -> bool {
        self.osm_id == GUEST
    }
}

fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::rename(from, to)
}

/// Moves all files of a folder. One that is there already stays, because it has the same name and so the same
/// contents.
fn move_all(from: &Path, to: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(from) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            move_all(&entry.path(), &target)?;
        } else if !target.exists() {
            move_file(&entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Gives everything that was added without an account to the mapper who has signed in. It can be stopped at any
/// moment, and does the rest the next time.
///
/// Nobody else may have one of the two folders open.
pub fn move_in(files: &Path, cache: &Path, osm_id: i64) -> local::Result<()> {
    let folder = |osm_id| files.join(session::folder(osm_id));
    let (guest, own) = (folder(GUEST), folder(osm_id));
    if osm_id == GUEST || !guest.exists() {
        return Ok(());
    }
    // Whoever only signs in to publish has not asked for an AI.
    if !Choice::is_chosen(files, GUEST)
        && !Choice::is_chosen(files, osm_id)
        && !Local::open(&guest)?.records().is_empty()
    {
        Choice::load(files, GUEST).save(files, GUEST);
    }
    if own.exists() {
        for name in FOLDERS {
            move_all(&guest.join(name), &own.join(name))?;
        }
        Local::open(&own)?.take_over(&Local::open(&guest)?)?;
        if Choice::is_chosen(files, GUEST) {
            Choice::load(files, GUEST).save(files, osm_id);
        }
        fs::remove_dir_all(&guest)?;
    } else {
        fs::rename(&guest, &own)?;
    }
    // The pieces of the map can be fetched again.
    #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
    let _ = fs::remove_dir_all(cache.join(session::folder(GUEST)));
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{
        ai::Ai,
        local::{Walk, tests::record},
    };

    fn fill(files: &Path, osm_id: i64, name: &str, sha256: &str) {
        let folder = files.join(session::folder(osm_id));
        let local = Local::open(&folder).unwrap();
        let walk = Walk {
            id: name.into(),
            created_at: 1,
        };
        local.add(&walk, record(name, name, sha256)).unwrap();
        fs::create_dir_all(folder.join("photos")).unwrap();
        fs::write(folder.join(format!("photos/original-{sha256}")), sha256).unwrap();
        fs::create_dir_all(folder.join("outbox").join(name)).unwrap();
        fs::write(folder.join(format!("outbox/{name}/x.photo")), "x").unwrap();
    }

    fn ids(files: &Path, osm_id: i64) -> Vec<String> {
        let local = Local::open(&files.join(session::folder(osm_id))).unwrap();
        let mut ids = local.each(|record| Some(record.id.clone()));
        ids.sort();
        ids
    }

    #[test]
    fn what_a_guest_added_goes_to_whoever_signs_in() {
        let folder = tempfile::tempdir().unwrap();
        let (files, cache) = (folder.path().join("files"), folder.path().join("cache"));
        move_in(&files, &cache, 7).unwrap();
        fill(&files, GUEST, "a", "1");
        move_in(&files, &cache, 7).unwrap();
        assert_eq!(ids(&files, 7), ["a"]);
        assert!(!files.join("user-0").exists());
        assert!(
            !Choice::load(&files, 7).is_pinhole_on,
            "they did not ask for it"
        );

        // They come back later, and have added something without signing in.
        fill(&files, GUEST, "b", "2");
        let chosen = Choice {
            is_pinhole_on: true,
            first: Ai::ChatGpt,
        };
        chosen.save(&files, GUEST);
        move_in(&files, &cache, 7).unwrap();
        assert_eq!(ids(&files, 7), ["a", "b"]);
        assert_eq!(Choice::load(&files, 7), chosen);
        let own = files.join("user-7");
        for name in [
            "photos/original-1",
            "photos/original-2",
            "outbox/a/x.photo",
            "outbox/b/x.photo",
        ] {
            assert!(own.join(name).exists(), "{name}");
        }
        // Nobody else gets anything.
        move_in(&files, &cache, 8).unwrap();
        assert!(!files.join("user-8").exists());
    }

    #[test]
    fn moving_in_can_be_stopped_at_any_moment() {
        // How far it came, by what is in both folders afterwards.
        for stop in 0..3 {
            let folder = tempfile::tempdir().unwrap();
            let (files, cache) = (folder.path().join("files"), folder.path().join("cache"));
            fill(&files, 7, "a", "1");
            fill(&files, GUEST, "b", "2");
            let (guest, own) = (files.join("user-0"), files.join("user-7"));
            if stop > 0 {
                move_all(&guest.join("photos"), &own.join("photos")).unwrap();
            }
            if stop > 1 {
                let (own, guest) = (Local::open(&own).unwrap(), Local::open(&guest).unwrap());
                own.take_over(&guest).unwrap();
            }
            move_in(&files, &cache, 7).unwrap();
            assert_eq!(ids(&files, 7), ["a", "b"], "{stop}");
            assert!(own.join("photos/original-2").exists() && !guest.exists());
        }
    }

    #[test]
    fn an_owner_stays_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        assert!(Owner::load(folder.path()).is_guest());
        let anna = Owner {
            osm_id: 7,
            name: "Anna".into(),
        };
        anna.save(folder.path());
        assert_eq!(Owner::load(folder.path()), anna);
    }
}
