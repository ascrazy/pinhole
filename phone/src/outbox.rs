//! Photos waiting to be uploaded, as files, so that closing the app loses nothing.
//!
//! `<folder>/<walk id>/<time taken>_<hash>.photo`. Picking a photo twice stores it once.

use std::{
    fs,
    io::{self, Cursor},
    path::{Path, PathBuf},
};

use chrono::NaiveDateTime;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub struct Outbox {
    folder: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub walk_id: String,
    pub sha256: String,
    /// The camera's own clock, in the same form as the backend's.
    pub captured_local: Option<String>,
    pub path: PathBuf,
}

pub fn new_id() -> String {
    Uuid::now_v7().to_string()
}

const NO_TIME: &str = "none"; // Sorts after every time.

fn captured_local(photo: &[u8]) -> Option<String> {
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(photo))
        .ok()?;
    let field = exif.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)?;
    let exif::Value::Ascii(parts) = &field.value else {
        return None;
    };
    let text = String::from_utf8_lossy(parts.first()?).trim().to_owned();
    let time = NaiveDateTime::parse_from_str(&text, "%Y:%m:%d %H:%M:%S").ok()?;
    Some(time.format("%Y-%m-%dT%H:%M:%S").to_string())
}

impl Outbox {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Stores a photo. It counts as waiting only once it is complete.
    pub fn add(&self, walk_id: &str, photo: &[u8]) -> io::Result<()> {
        let folder = self.folder.join(walk_id);
        fs::create_dir_all(&folder)?;
        let hash: String = Sha256::digest(photo)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let time = captured_local(photo).unwrap_or_else(|| NO_TIME.into());
        let path = folder.join(format!("{time}_{hash}.photo"));
        let partial = path.with_extension("partial");
        fs::write(&partial, photo)?;
        fs::File::open(&partial)?.sync_all()?;
        fs::rename(partial, path)
    }

    /// In the order the photos were taken.
    pub fn waiting(&self) -> io::Result<Vec<Waiting>> {
        let mut all = Vec::new();
        for walk in list(&self.folder)? {
            for path in list(&walk)? {
                if path
                    .extension()
                    .is_none_or(|extension| extension != "photo")
                {
                    continue;
                }
                let Some((time, sha256)) = stem(&path)
                    .split_once('_')
                    .map(|(time, hash)| (time.to_owned(), hash.to_owned()))
                else {
                    continue;
                };
                all.push(Waiting {
                    walk_id: stem(&walk),
                    sha256,
                    captured_local: (time != NO_TIME).then_some(time),
                    path,
                });
            }
        }
        all.sort_by(|a, b| a.path.file_name().cmp(&b.path.file_name()));
        Ok(all)
    }

    pub fn remove(&self, photo: &Waiting) -> io::Result<()> {
        match fs::remove_file(&photo.path) {
            // It is elsewhere now.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            removed => removed?,
        }
        #[expect(
            clippy::let_underscore_must_use,
            reason = "fails while the walk still has photos"
        )]
        let _ = fs::remove_dir(self.folder.join(&photo.walk_id));
        Ok(())
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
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

    const SIGN: &[u8] = include_bytes!("../../tests/data/sign-rotated-gps.jpg");

    #[test]
    fn photos_wait_by_time_until_removed() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path().join("outbox");
        let outbox = Outbox::new(place.clone());
        assert!(outbox.waiting().unwrap().is_empty());
        let (first, second) = (new_id(), new_id());
        outbox.add(&first, b"no time").unwrap();
        outbox.add(&second, SIGN).unwrap();
        outbox.add(&second, SIGN).unwrap();
        // A copy that was cut off does not count.
        fs::write(place.join(&first).join("none_x.partial"), "x").unwrap();

        // A new Outbox sees the same: nothing is only in memory.
        let outbox = Outbox::new(place);
        let waiting = outbox.waiting().unwrap();
        assert_eq!(waiting.len(), 2);
        assert_eq!(fs::read(&waiting[0].path).unwrap(), SIGN);
        assert_eq!(
            (waiting[0].walk_id.as_str(), waiting[0].sha256.len()),
            (second.as_str(), 64)
        );
        assert_eq!(waiting[0].captured_local.as_ref().unwrap().len(), 19);
        assert_eq!(
            (waiting[1].walk_id.as_str(), &waiting[1].captured_local),
            (first.as_str(), &None)
        );
        for photo in &waiting {
            outbox.remove(photo).unwrap();
        }
        assert!(outbox.waiting().unwrap().is_empty());
    }
}
