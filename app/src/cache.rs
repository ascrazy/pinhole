//! Files that can be made or fetched again, or that the app can do without.

use std::{fs, path::Path};

use serde::Serialize;

/// Best effort: a file that is missing next time only costs time.
pub fn write(path: &Path, bytes: &[u8]) {
    if let Some(folder) = path.parent() {
        #[expect(clippy::let_underscore_must_use, reason = "then writing fails too")]
        let _ = fs::create_dir_all(folder);
    }
    let partial = path.with_extension("partial");
    if fs::write(&partial, bytes).is_ok() {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the app can do without the file"
        )]
        let _ = fs::rename(partial, path);
    }
}

pub fn write_json(path: &Path, value: &impl Serialize) {
    if let Ok(bytes) = serde_json::to_vec(value) {
        write(path, &bytes);
    }
}
