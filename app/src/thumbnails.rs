//! Makes the copies of new photos: small ones for the lists, and large ones for looking at closely.

use std::{
    fs,
    sync::{Arc, Mutex},
    thread,
};

use pinhole_ai::photo;

use crate::{
    outbox::{Outbox, Waiting},
    photos::Photos,
    worker::{News, Tell},
};

/// Small copies that are made at once.
const THREADS: usize = 3;

/// The file that was picked. It moves once the server knows the photo.
fn original(photo: &Waiting, photos: &Photos) -> Option<Vec<u8>> {
    let waiting = fs::read(&photo.path).ok();
    waiting.or_else(|| photos.original(&photo.sha256))
}

/// Makes small copies in the background, in the given order. Large copies come after all of them. They
/// take longer, and are needed for a photo that is opened, and before its original can go.
pub fn make(new: Vec<Waiting>, photos: &Photos, tell: &Tell) {
    let all = new.clone();
    let queue = Arc::new(Mutex::new(new.into_iter()));
    let start = |_| {
        let (queue, photos, tell) = (Arc::clone(&queue), photos.clone(), Arc::clone(tell));
        thread::spawn(move || {
            loop {
                let next = queue.lock().ok().and_then(|mut photos| photos.next());
                let Some(photo) = next else { return };
                if let Some(small) = small(&photo.sha256, || original(&photo, &photos), &photos) {
                    tell(News::Thumbnail(photo.sha256, small));
                }
            }
        })
    };
    let threads: Vec<_> = (0..THREADS).map(start).collect();
    let photos = photos.clone();
    thread::spawn(move || {
        for thread in threads {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "fails only if it panicked, which Rust has reported already"
            )]
            let _ = thread.join();
        }
        for photo in all {
            if !photos.has_large(&photo.sha256)
                && let Some(original) = original(&photo, &photos)
            {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "it is tried again when needed"
                )]
                let _ = photos.enlarge(&photo.sha256, &original);
            }
        }
    });
}

/// The small copy, which is made if it is missing.
fn small(sha256: &str, from: impl FnOnce() -> Option<Vec<u8>>, photos: &Photos) -> Option<Vec<u8>> {
    photos.small(sha256).or_else(|| {
        let small = photo::thumbnail(&from()?).ok()?;
        photos.put_small(sha256, &small);
        Some(small)
    })
}

/// Makes a small copy again that could not be saved before.
pub fn again(sha256: &str, photos: &Photos) -> Option<Vec<u8>> {
    let larger = || photos.large(sha256).map(|(_, large)| large);
    small(
        sha256,
        || larger().or_else(|| photos.original(sha256)),
        photos,
    )
}

/// Makes the large copy of one photo at once, because the mapper looks at it.
pub fn enlarge(sha256: String, outbox: &Outbox, photos: &Photos, tell: &Tell) {
    let (outbox, photos, tell) = (outbox.clone(), photos.clone(), Arc::clone(tell));
    thread::spawn(move || {
        let waiting = || {
            let waiting = outbox.waiting().ok()?;
            let photo = waiting.into_iter().find(|photo| photo.sha256 == sha256)?;
            original(&photo, &photos)
        };
        let original = waiting().or_else(|| photos.original(&sha256));
        let large = original.and_then(|original| photos.enlarge(&sha256, &original).ok());
        if let Some((large, _)) = large {
            let path = photos.large_path(&sha256);
            tell(News::Large(sha256, path, large));
        }
    });
}
