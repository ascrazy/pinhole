//! Small copies of photos, kept in the cache folder under the photo's hash.

use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use image::{DynamicImage, ImageDecoder, ImageReader, codecs::jpeg::JpegEncoder};

use crate::{
    cache,
    outbox::Waiting,
    worker::{News, Tell},
};

const EDGE: u32 = 512;
/// A decoded phone photo takes about 50 MB, so only a few at once.
const THREADS: usize = 3;

pub fn path(folder: &Path, sha256: &str) -> PathBuf {
    folder.join(format!("thumbnail-{sha256}.jpg"))
}

/// Makes thumbnails of photos on this phone in the background, in the given order.
pub fn make(photos: Vec<Waiting>, folder: &Path, tell: &Tell) {
    let queue = Arc::new(Mutex::new(photos.into_iter()));
    for _ in 0..THREADS {
        let (queue, folder, tell) = (Arc::clone(&queue), folder.to_owned(), Arc::clone(tell));
        std::thread::spawn(move || {
            loop {
                let next = queue.lock().ok().and_then(|mut photos| photos.next());
                let Some(photo) = next else { return };
                let path = path(&folder, &photo.sha256);
                let small = fs::read(&path).ok().or_else(|| {
                    let small = shrink(&fs::read(&photo.path).ok()?)?;
                    cache::write(&path, &small);
                    Some(small)
                });
                if let Some(small) = small {
                    tell(News::Thumbnail(photo.sha256, small));
                }
            }
        });
    }
}

fn shrink(photo: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = ImageReader::new(Cursor::new(photo))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = decoder.orientation().ok()?;
    // Shrinking before turning is much less work.
    let mut small = DynamicImage::from_decoder(decoder)
        .ok()?
        .thumbnail(EDGE, EDGE);
    small.apply_orientation(orientation);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode_image(&small.to_rgb8())
        .ok()?;
    Some(jpeg)
}
