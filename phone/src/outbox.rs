//! Photos waiting to be uploaded, as files, so that closing the app loses nothing.
//!
//! `<folder>/<walk id>/<photo id>.photo`. Both are UUIDs that sort by time.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use uuid::Uuid;

pub struct Outbox {
    folder: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Waiting {
    pub walk_id: String,
    pub path: PathBuf,
}

pub fn new_id() -> String {
    Uuid::now_v7().to_string()
}

impl Outbox {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// Stores a photo. It counts as waiting only once it is complete.
    pub fn add(&self, walk_id: &str, photo: &[u8]) -> io::Result<()> {
        let folder = self.folder.join(walk_id);
        fs::create_dir_all(&folder)?;
        let path = folder.join(format!("{}.photo", new_id()));
        let partial = path.with_extension("partial");
        fs::write(&partial, photo)?;
        fs::File::open(&partial)?.sync_all()?;
        fs::rename(partial, path)
    }

    /// Oldest first.
    pub fn waiting(&self) -> io::Result<Vec<Waiting>> {
        let mut all = Vec::new();
        for walk in list(&self.folder)? {
            let walk_id = name(&walk);
            // Anything else in here is not ours.
            if Uuid::parse_str(&walk_id).is_err() {
                continue;
            }
            for path in list(&walk)? {
                if path.extension().is_some_and(|e| e == "photo") {
                    all.push(Waiting {
                        walk_id: walk_id.clone(),
                        path,
                    });
                }
            }
        }
        all.sort_by(|a, b| a.path.file_name().cmp(&b.path.file_name()));
        Ok(all)
    }

    pub fn remove(&self, photo: &Waiting) -> io::Result<()> {
        fs::remove_file(&photo.path)?;
        // Fails while the walk still has photos, which is fine.
        let _ = fs::remove_dir(self.folder.join(&photo.walk_id));
        Ok(())
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn list(folder: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(folder) {
        Ok(entries) => entries.map(|entry| Ok(entry?.path())).collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn photos_wait_in_order_until_removed() {
        let folder = tempfile::tempdir().unwrap();
        let outbox = Outbox::new(folder.path().join("outbox"));
        assert!(outbox.waiting().unwrap().is_empty());
        let (first, second) = (new_id(), new_id());
        outbox.add(&second, b"a").unwrap();
        outbox.add(&first, b"b").unwrap();
        outbox.add(&second, b"c").unwrap();
        // A copy that was cut off does not count.
        fs::write(
            folder.path().join("outbox").join(&first).join("x.partial"),
            "x",
        )
        .unwrap();

        // A new Outbox sees the same: nothing is only in memory.
        let outbox = Outbox::new(folder.path().join("outbox"));
        let waiting = outbox.waiting().unwrap();
        let contents: Vec<_> = waiting.iter().map(|w| fs::read(&w.path).unwrap()).collect();
        assert_eq!(contents, [b"a", b"b", b"c"]);
        assert_eq!(waiting[1].walk_id, first);
        for photo in &waiting {
            outbox.remove(photo).unwrap();
        }
        assert!(outbox.waiting().unwrap().is_empty());
    }
}
