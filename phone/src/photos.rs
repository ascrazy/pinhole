//! The pictures of one mapper's photos. The server never gets them, so what is in this folder is all that
//! Pinhole has. Android deletes it only together with the app.
//!
//! Each photo is known by the hash of the file that was picked, which needs neither a server nor an
//! account:
//!
//! - `original-<hash>`: the file itself, until it is read.
//! - `large-<hash>.jpg`: a copy in which small letters can still be read. It stays.
//! - `small-<hash>.jpg`: for the lists.
//!
//! Before all of that, a new photo is in the [`outbox`](crate::outbox) until the server knows that it exists.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use pinhole_ai::photo::{self, ImageError};
use uuid::Uuid;

use crate::ahead::{large_file, thumbnail_file};

const ORIGINAL: &str = "original-";
/// Under which name older versions of the app kept uploaded photos in the cache until they were read.
const OLD_ORIGINAL: &str = "unread-";

/// Which photos this phone has, by their hashes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Here {
    /// Those in which small letters can be read, or of which such a copy can be made.
    pub sharp: HashSet<String>,
    /// Those of which there is at least a small copy.
    pub any: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct Photos {
    folder: PathBuf,
    /// Has copies of photos that an older version of the app uploaded. Android can empty it.
    cache: PathBuf,
}

/// Decoded photos need much memory, so only one at a time is made smaller, except for small copies.
pub fn one_at_a_time<T>(work: impl FnOnce() -> T) -> T {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    work()
}

/// Writes a file completely or not at all. Nothing else has these pictures.
fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    // Two threads can make the same copy.
    let partial = path.with_extension(format!("{}.partial", Uuid::new_v4().simple()));
    let write = || {
        let mut file = File::create(&partial)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&partial, path)
    };
    let written = write();
    if written.is_err() {
        remove(&partial);
    }
    written
}

fn remove(path: &Path) {
    #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
    let _ = fs::remove_file(path);
}

/// Whether nobody writes to it any more.
fn is_old(path: &Path) -> bool {
    let changed = fs::metadata(path).and_then(|file| file.modified());
    changed.is_ok_and(|at| {
        at.elapsed()
            .is_ok_and(|age| age > Duration::from_secs(60 * 60))
    })
}

fn names(folder: &Path) -> impl Iterator<Item = String> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    files.map(|file| file.file_name().to_string_lossy().into_owned())
}

/// The hash in a name like `large-<hash>.jpg`.
fn hash_in<'a>(name: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let hash = name.strip_prefix(start)?.strip_suffix(end)?;
    (!hash.contains('.')).then_some(hash)
}

impl Photos {
    /// `files` and `cache` are the folders of whoever these photos belong to.
    pub fn new(files: &Path, cache: &Path) -> Self {
        Self {
            folder: files.join("photos"),
            cache: cache.to_owned(),
        }
    }

    fn original_path(&self, sha256: &str) -> PathBuf {
        self.folder.join(format!("{ORIGINAL}{sha256}"))
    }

    pub fn large_path(&self, sha256: &str) -> PathBuf {
        self.folder.join(format!("large-{sha256}.jpg"))
    }

    fn small_path(&self, sha256: &str) -> PathBuf {
        self.folder.join(format!("small-{sha256}.jpg"))
    }

    /// Takes a photo over from where it waited. From now on, it can be read.
    pub fn take(&self, sha256: &str, file: &Path) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        fs::rename(file, self.original_path(sha256))
    }

    /// Takes over what an older version of the app left in the cache for reading. The server knows these
    /// photos already.
    pub fn take_old(&self) {
        for name in names(&self.cache) {
            if let Some(sha256) = hash_in(&name, OLD_ORIGINAL, ".photo") {
                #[expect(clippy::let_underscore_must_use, reason = "the server has it, too")]
                let _ = self.take(sha256, &self.cache.join(&name));
            }
        }
    }

    pub fn original(&self, sha256: &str) -> Option<Vec<u8>> {
        fs::read(self.original_path(sha256)).ok()
    }

    pub fn small(&self, sha256: &str) -> Option<Vec<u8>> {
        let old = || fs::read(self.cache.join(thumbnail_file(sha256)));
        fs::read(self.small_path(sha256)).or_else(|_| old()).ok()
    }

    pub fn has_small(&self, sha256: &str) -> bool {
        self.small_path(sha256).exists()
    }

    /// The large copy, and the file that has it.
    pub fn large(&self, sha256: &str) -> Option<(PathBuf, Vec<u8>)> {
        let old = self.cache.join(large_file(sha256));
        let read = |path: PathBuf| fs::read(&path).ok().map(|bytes| (path, bytes));
        read(self.large_path(sha256)).or_else(|| read(old))
    }

    /// Without it, for example because the disk is full, it is made again when somebody needs it.
    pub fn put_small(&self, sha256: &str, jpeg: &[u8]) {
        #[expect(clippy::let_underscore_must_use, reason = "it can be made again")]
        let _ = save(&self.small_path(sha256), jpeg);
    }

    pub fn has_large(&self, sha256: &str) -> bool {
        self.large_path(sha256).exists()
    }

    /// Makes the large copy from the original, unless it is there. Also says whether it is saved.
    pub fn enlarge(&self, sha256: &str, original: &[u8]) -> Result<(Vec<u8>, bool), ImageError> {
        let path = self.large_path(sha256);
        one_at_a_time(|| {
            if let Ok(jpeg) = fs::read(&path) {
                return Ok((jpeg, true));
            }
            let jpeg = photo::large(original)?;
            let is_saved = save(&path, &jpeg).is_ok();
            Ok((jpeg, is_saved))
        })
    }

    /// The original can go, once there is a copy in which small letters can be read. If the disk is too full
    /// for that, the original stays.
    pub fn was_read(&self, sha256: &str) {
        if let Some(original) = self.original(sha256)
            && matches!(self.enlarge(sha256, &original), Ok((_, true)))
        {
            remove(&self.original_path(sha256));
        }
    }

    /// The server went back to a copy of its database in which the photo was not read yet. The large copy
    /// has to do.
    pub fn read_again(&self, sha256: &str) {
        if let (None, Some((_, large))) = (self.original(sha256), self.large(sha256)) {
            #[expect(clippy::let_underscore_must_use, reason = "the next start tries again")]
            let _ = save(&self.original_path(sha256), &large);
        }
    }

    /// The hashes of all photos that may still have to be read.
    pub fn to_read(&self) -> Vec<String> {
        let mut all: Vec<_> = names(&self.folder)
            .filter_map(|name| hash_in(&name, ORIGINAL, "").map(str::to_owned))
            .collect();
        all.sort();
        all
    }

    pub fn here(&self) -> Here {
        let mut here = Here::default();
        for name in names(&self.folder).chain(names(&self.cache)) {
            let sharp = hash_in(&name, ORIGINAL, "").or_else(|| hash_in(&name, "large-", ".jpg"));
            let small = || {
                let small = hash_in(&name, "small-", ".jpg");
                small.or_else(|| hash_in(&name, "thumbnail-", ".jpg"))
            };
            if let Some(sha256) = sharp {
                here.sharp.insert(sha256.to_owned());
            }
            if let Some(sha256) = sharp.or_else(small) {
                here.any.insert(sha256.to_owned());
            }
        }
        here
    }

    /// The mapper removed a photo.
    pub fn remove(&self, sha256: &str) {
        for path in [
            self.original_path(sha256),
            self.large_path(sha256),
            self.small_path(sha256),
            self.cache.join(large_file(sha256)),
            self.cache.join(thumbnail_file(sha256)),
        ] {
            remove(&path);
        }
    }

    /// Deletes all photos that are not among `known`, for example because the mapper removed them on another
    /// phone, and what was left behind by an app that was stopped while writing.
    pub fn keep_only(&self, known: &HashSet<&str>) {
        let mut hashes = HashMap::<String, Vec<String>>::new();
        for name in names(&self.folder) {
            let hash = name.split_once('-').map_or("", |(_, rest)| rest);
            let hash = hash.split('.').next().unwrap_or_default().to_owned();
            hashes.entry(hash).or_default().push(name);
        }
        for (hash, names) in hashes {
            let is_known = known.contains(hash.as_str());
            for name in names {
                let path = self.folder.join(&name);
                if !is_known || name.ends_with(".partial") && is_old(&path) {
                    remove(&path);
                }
            }
        }
    }

    /// The account was deleted.
    pub fn delete(&self) {
        #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const SIGN: &[u8] = include_bytes!("../../tests/data/sign-rotated-gps.jpg");

    fn photos() -> (tempfile::TempDir, Photos) {
        let folder = tempfile::tempdir().unwrap();
        let photos = Photos::new(&folder.path().join("files"), &folder.path().join("cache"));
        fs::create_dir_all(&photos.cache).unwrap();
        (folder, photos)
    }

    fn put(photos: &Photos, folder: &Path, sha256: &str) {
        let waiting = folder.join("waiting");
        fs::write(&waiting, SIGN).unwrap();
        photos.take(sha256, &waiting).unwrap();
        assert!(!waiting.exists());
    }

    fn all(hashes: &[&str]) -> HashSet<String> {
        hashes.iter().map(|hash| (*hash).to_owned()).collect()
    }

    #[test]
    fn an_original_goes_once_it_is_read_and_its_copy_stays() {
        let (folder, photos) = photos();
        put(&photos, folder.path(), "a");
        assert_eq!(photos.to_read(), ["a"]);
        assert_eq!(photos.here().sharp, all(&["a"]));
        photos.was_read("a");
        assert_eq!((photos.to_read().len(), photos.original("a")), (0, None));
        let (path, large) = photos.large("a").unwrap();
        assert_eq!(large, photo::large(SIGN).unwrap());
        assert!(path.starts_with(folder.path().join("files")));
        assert_eq!(photos.here().sharp, all(&["a"]));
        // The server can forget that, after a restored backup.
        photos.read_again("a");
        assert_eq!(photos.to_read(), ["a"]);

        photos.put_small("a", b"small");
        photos.remove("a");
        assert_eq!(photos.here(), Here::default());
    }

    #[test]
    fn an_original_stays_if_there_is_no_room_for_its_copy() {
        let (folder, photos) = photos();
        put(&photos, folder.path(), "a");
        // Something is in the way, which fails like a full disk.
        fs::create_dir(photos.large_path("a")).unwrap();
        photos.was_read("a");
        assert_eq!(photos.original("a").unwrap(), SIGN);
        let (shown, is_saved) = photos.enlarge("a", SIGN).unwrap();
        assert!(!is_saved && image::load_from_memory(&shown).is_ok());
        // No half a file is left.
        assert_eq!(names(&photos.folder).count(), 2);
    }

    #[test]
    fn what_an_older_app_left_is_used() {
        let (_folder, photos) = photos();
        let old = |name: &str, bytes: &[u8]| fs::write(photos.cache.join(name), bytes).unwrap();
        old("unread-a.photo", SIGN);
        old("large-b.jpg", b"large");
        old("thumbnail-c.jpg", b"small");
        photos.take_old();
        assert_eq!(photos.original("a").unwrap(), SIGN);
        assert_eq!(photos.large("b").unwrap().1, b"large");
        assert_eq!(photos.small("c").unwrap(), b"small");
        let here = photos.here();
        assert_eq!(
            (here.sharp, here.any),
            (all(&["a", "b"]), all(&["a", "b", "c"]))
        );
    }

    #[test]
    fn photos_that_are_gone_elsewhere_go_here_too() {
        let (folder, photos) = photos();
        for sha256 in ["a", "b"] {
            put(&photos, folder.path(), sha256);
            photos.put_small(sha256, b"small");
        }
        let writing = photos.folder.join("large-a.x.partial");
        fs::write(&writing, "half").unwrap();
        photos.keep_only(&HashSet::from(["a"]));
        assert_eq!(photos.here().any, all(&["a"]));
        assert!(writing.exists(), "somebody may be writing it");
    }
}
