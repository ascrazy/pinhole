//! Files that can be made or fetched again, or that the app can do without.

use std::{fs, path::Path};

/// Best effort: a file that is missing next time only costs time.
pub fn write(path: &Path, bytes: &[u8]) {
    if let Some(folder) = path.parent() {
        let _ = fs::create_dir_all(folder);
    }
    let partial = path.with_extension("partial");
    if fs::write(&partial, bytes).is_ok() {
        let _ = fs::rename(partial, path);
    }
}
