//! Makes a ticket for each new photo, one after the other, on a thread of its own. Looking into a photo takes a
//! moment, and nothing else should wait for it.

use std::{
    fs,
    io::ErrorKind,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

use pinhole_ai::photo;
use pinhole_api::{Photo, Taken};
use pinhole_core::record::Record;

use crate::{
    local::{Local, Walk, now_ms},
    outbox::{Waiting, new_id},
    photos::Photos,
    worker::Nudge,
};

/// Why there is no ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// This photo is of no use.
    BadPhoto(String),
    /// It does not say where it was taken. True if there are only zeros instead.
    NoLocation(bool),
    /// It may work later, for example when there is space again.
    Later(String),
}

/// Whether it was there before.
pub type Added = (Waiting, Result<bool, Trouble>);

pub struct Adding {
    photos: Sender<Waiting>,
    results: Receiver<Added>,
    /// The photo that is being looked into.
    pub current: Option<Waiting>,
}

impl Adding {
    /// The thread ends when this is dropped, after the photo that it is busy with.
    pub fn start(local: &Arc<Local>, photos: &Photos, nudge: &Nudge) -> Self {
        let (local, copies, nudge) = (Arc::clone(local), photos.clone(), Arc::clone(nudge));
        let (photos, jobs) = channel::<Waiting>();
        let (tell, results) = channel();
        thread::spawn(move || {
            for photo in jobs {
                let result = add(&local, &photo, &copies);
                if tell.send((photo, result)).is_err() {
                    return;
                }
                nudge();
            }
        });
        Self {
            photos,
            results,
            current: None,
        }
    }

    pub fn add(&mut self, photo: Waiting) {
        // Fails only if the thread has ended, which it does not before this is dropped.
        if self.photos.send(photo.clone()).is_ok() {
            self.current = Some(photo);
        }
    }

    /// The photo that has a ticket now, or that failed, since the last time.
    pub fn finished(&mut self) -> Option<Added> {
        let result = self.results.try_recv().ok()?;
        self.current = None;
        Some(result)
    }
}

/// Each step can be repeated, so it does not matter where the app is stopped. The file moves last.
fn add(local: &Local, photo: &Waiting, copies: &Photos) -> Result<bool, Trouble> {
    let bad = |error: photo::ImageError| Trouble::BadPhoto(error.to_string());
    let later = |error: &dyn std::fmt::Display| Trouble::Later(error.to_string());
    let bytes = fs::read(&photo.path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => Trouble::BadPhoto(error.to_string()),
        // It must not be given up, because nothing else has it.
        _ => later(&error),
    })?;
    // New ones never get here. An older version of the app may have left some.
    let taken = Taken::of_photo(&bytes);
    let Some(location) = taken.location() else {
        return Err(Trouble::NoLocation(taken == Taken::Blank));
    };
    let new = photo::describe(&bytes, location).map_err(bad)?;
    // Only this notices that the file is damaged.
    if !copies.has_small(&photo.sha256) {
        copies.put_small(&photo.sha256, &photo::thumbnail(&bytes).map_err(bad)?);
    }
    let walk = Walk {
        id: photo.walk_id.clone(),
        created_at: now_ms(),
    };
    let walk = local
        .walks()
        .into_iter()
        .find(|known| known.id == walk.id)
        .unwrap_or(walk);
    let described = Photo {
        id: new_id(),
        sha256: new.sha256,
        width: new.width,
        height: new.height,
        captured_local: new.captured_local,
        captured_offset: new.captured_offset,
        read_by: None,
        on_server: false,
    };
    let at = (location.lat, location.lon);
    let record = Record::new(new_id(), walk.id.clone(), described, at, new_id(), now_ms());
    let known = local.add(&walk, record).map_err(|error| later(&error))?;
    copies
        .take(&photo.sha256, &photo.path)
        .map_err(|error| later(&error))?;
    Ok(known.is_some())
}
