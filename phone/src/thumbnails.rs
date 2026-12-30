//! Copies of photos, kept in the cache folder under the photo's hash: small ones, and large ones for
//! looking at closely. The server has both as well, but what this phone makes costs no data.

use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use image::{
    DynamicImage, ImageDecoder, ImageReader, codecs::jpeg::JpegEncoder, imageops::FilterType,
};

use crate::{
    ahead, cache,
    outbox::Waiting,
    worker::{News, Tell},
};

const EDGE: u32 = 512;
/// The same as on the server, see ai/src/photo.rs.
const LARGE_EDGE: u32 = 2000;
/// A decoded phone photo takes about 50 MB, so only a few at once.
const THREADS: usize = 3;

pub fn path(folder: &Path, sha256: &str) -> PathBuf {
    folder.join(ahead::thumbnail_file(sha256))
}

/// Makes thumbnails of photos on this phone in the background, in the given order. Large copies come
/// after all of them, one at a time, unless the original is gone by then because it was uploaded.
pub fn make(photos: Vec<Waiting>, folder: &Path, tell: &Tell) {
    let first: Vec<_> = photos.iter().take(ahead::PHOTOS).cloned().collect();
    let queue = Arc::new(Mutex::new(photos.into_iter()));
    let start = |_| {
        let (queue, folder, tell) = (Arc::clone(&queue), folder.to_owned(), Arc::clone(tell));
        std::thread::spawn(move || {
            loop {
                let next = queue.lock().ok().and_then(|mut photos| photos.next());
                let Some(photo) = next else { return };
                let path = path(&folder, &photo.sha256);
                let small = fs::read(&path).ok().or_else(|| {
                    let small = shrink(&fs::read(&photo.path).ok()?, EDGE)?;
                    cache::write(&path, &small);
                    Some(small)
                });
                if let Some(small) = small {
                    tell(News::Thumbnail(photo.sha256, small));
                }
            }
        })
    };
    let threads: Vec<_> = (0..THREADS).map(start).collect();
    let folder = folder.to_owned();
    std::thread::spawn(move || {
        for thread in threads {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "fails only if it panicked, which Rust has reported already"
            )]
            let _ = thread.join();
        }
        for photo in first {
            let path = folder.join(ahead::large_file(&photo.sha256));
            if path.exists() {
                continue;
            }
            let large = fs::read(&photo.path).ok();
            if let Some(large) = large.and_then(|photo| shrink(&photo, LARGE_EDGE)) {
                cache::write(&path, &large);
            }
        }
    });
}

/// Makes the large copy of one photo at once, for `path`, because the mapper looks at it.
pub fn enlarge(photo: Waiting, path: PathBuf, tell: &Tell) {
    let tell = Arc::clone(tell);
    std::thread::spawn(move || {
        let large = fs::read(&photo.path).ok();
        if let Some(large) = large.and_then(|photo| shrink(&photo, LARGE_EDGE)) {
            cache::write(&path, &large);
            tell(News::Large(photo.sha256, path, large));
        }
    });
}

fn shrink(photo: &[u8], edge: u32) -> Option<Vec<u8>> {
    let mut decoder = ImageReader::new(Cursor::new(photo))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = decoder.orientation().ok()?;
    let photo = DynamicImage::from_decoder(decoder).ok()?;
    // Shrinking before turning is much less work.
    let (mut small, quality) = if edge <= EDGE {
        (photo.thumbnail(edge, edge), 80)
    } else if photo.width().max(photo.height()) <= edge {
        (photo, 85)
    } else {
        // Slower, and keeps small letters readable.
        (photo.resize(edge, edge, FilterType::CatmullRom), 85)
    };
    small.apply_orientation(orientation);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality)
        .encode_image(&small.to_rgb8())
        .ok()?;
    Some(jpeg)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn copies_look_like_those_of_the_server() {
        const SIGN: &[u8] = include_bytes!("../../tests/data/sign-rotated-gps.jpg");
        let size = |bytes: &[u8]| {
            let photo = image::load_from_memory(bytes).unwrap();
            (photo.width(), photo.height())
        };
        let theirs = pinhole::images::large(SIGN).unwrap();
        assert_eq!(size(&shrink(SIGN, LARGE_EDGE).unwrap()), size(&theirs));

        let folder = tempfile::tempdir().unwrap();
        let photo = Waiting {
            walk_id: "w".into(),
            sha256: "abc".into(),
            path: folder.path().join("original"),
            captured_local: None,
        };
        fs::write(&photo.path, SIGN).unwrap();
        make(vec![photo], folder.path(), &(Arc::new(|_| {}) as Tell));
        let large = folder.path().join(ahead::large_file("abc"));
        for _ in 0..2000 {
            if large.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(size(&fs::read(large).unwrap()), size(&theirs));
    }
}
