//! Who is connected to OpenStreetMap on this phone, to publish in their name. The photos belong to the phone and not
//! to them, see [`library`](crate::library).
//!
//! A connection can end by itself. Then this still says whose it was, so that they can sign in again.

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::cache;

/// Nobody is connected. OpenStreetMap has nobody with this number.
pub const GUEST: i64 = 0;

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

    pub fn is_known(files: &Path) -> bool {
        Self::file(files).exists()
    }

    /// The last one, or nobody.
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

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
