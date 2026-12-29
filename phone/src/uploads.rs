//! Uploads photos one after the other on a thread of its own. A photo takes many seconds on the
//! way, and nothing else should wait for it.

use std::{
    collections::HashSet,
    fs,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

use pinhole_api::{AddedPhoto, MAX_PHOTO_BYTES, PHOTO_TOO_LARGE, Taken};

use crate::{
    outbox::Waiting,
    server::{Error, Server},
};

pub type Uploaded = (Waiting, Result<AddedPhoto, Error>);

pub struct Uploads {
    photos: Sender<Waiting>,
    results: Receiver<Uploaded>,
    /// Bytes sent of the photo that is on its way, and its size.
    sent: Arc<AtomicU64>,
    size: u64,
    /// The photo that is on its way.
    pub current: Option<Waiting>,
}

impl Uploads {
    /// The thread ends when this is dropped, after the photo that is on its way.
    pub fn start(address: &str, session: Option<&str>) -> Self {
        let server = Server::for_uploads(address, session);
        let sent = Arc::new(AtomicU64::new(0));
        let (photos, jobs) = channel::<Waiting>();
        let (tell, results) = channel();
        let count = Arc::clone(&sent);
        thread::spawn(move || {
            let mut created = HashSet::new();
            for photo in jobs {
                let result = send(&server, &mut created, &photo, &count);
                if tell.send((photo, result)).is_err() {
                    return;
                }
            }
        });
        Self {
            photos,
            results,
            sent,
            size: 0,
            current: None,
        }
    }

    pub fn send(&mut self, photo: Waiting) {
        self.size = fs::metadata(&photo.path).map_or(0, |file| file.len());
        self.sent.store(0, Ordering::Relaxed);
        // Fails only if the thread has ended, which it does not before this is dropped.
        if self.photos.send(photo.clone()).is_ok() {
            self.current = Some(photo);
        }
    }

    /// The photo that has arrived, or failed, since the last time.
    pub fn finished(&mut self) -> Option<Uploaded> {
        let result = self.results.try_recv().ok()?;
        self.current = None;
        Some(result)
    }

    /// How much of the current photo is on its way, from 0 to 1.
    pub fn progress(&self) -> f32 {
        if self.size == 0 {
            return 0.0;
        }
        (self.sent.load(Ordering::Relaxed) as f32 / self.size as f32).min(1.0)
    }
}

fn send(
    server: &Server,
    created: &mut HashSet<String>,
    photo: &Waiting,
    sent: &AtomicU64,
) -> Result<AddedPhoto, Error> {
    let bytes = fs::read(&photo.path).map_err(|error| Error::BadPhoto(error.to_string()))?;
    // Sending all of it would take long, only for the server to say the same.
    if bytes.len() > MAX_PHOTO_BYTES {
        return Err(Error::BadPhoto(PHOTO_TOO_LARGE.into()));
    }
    // New ones never get here. An older version of the app may have left some.
    let taken = Taken::of_photo(&bytes);
    if taken.location().is_none() {
        return Err(Error::NoLocation(taken == Taken::Blank));
    }
    if !created.contains(&photo.walk_id) {
        server.create_walk(&photo.walk_id)?;
        created.insert(photo.walk_id.clone());
    }
    server.add_photo(&photo.walk_id, &bytes, sent)
}
