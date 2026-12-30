//! Tells the server about new photos, one after the other, on a thread of its own. It gets where and when they
//! were taken, but not the pictures. Reading a photo to find that out takes a moment, and so does a slow
//! connection, and nothing else should wait for it.

use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

use pinhole_ai::photo::{self, ImageError};
use pinhole_api::{AddedPhoto, Taken};

use crate::{
    outbox::Waiting,
    photos::Photos,
    server::{Error, Server},
};

pub type Added = (Waiting, Result<AddedPhoto, Error>);

pub struct Adding {
    photos: Sender<Waiting>,
    results: Receiver<Added>,
    /// The photo that the server is hearing of.
    pub current: Option<Waiting>,
}

impl Adding {
    /// The thread ends when this is dropped, after the photo that it is busy with.
    pub fn start(address: &str, session: Option<&str>, photos: &Photos) -> Self {
        let server = Server::new(address, session);
        let copies = photos.clone();
        let (photos, jobs) = channel::<Waiting>();
        let (tell, results) = channel();
        thread::spawn(move || {
            let mut created = HashSet::new();
            for photo in jobs {
                let result = add(&server, &mut created, &photo, &copies);
                if tell.send((photo, result)).is_err() {
                    return;
                }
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

    /// The photo that the server knows now, or that failed, since the last time.
    pub fn finished(&mut self) -> Option<Added> {
        let result = self.results.try_recv().ok()?;
        self.current = None;
        Some(result)
    }
}

impl From<ImageError> for Error {
    fn from(error: ImageError) -> Self {
        Self::BadPhoto(error.to_string())
    }
}

fn add(
    server: &Server,
    created: &mut HashSet<String>,
    photo: &Waiting,
    copies: &Photos,
) -> Result<AddedPhoto, Error> {
    let bytes = fs::read(&photo.path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => Error::BadPhoto(error.to_string()),
        // It must not be given up, because nothing else has it.
        _ => Error::Unavailable(error.to_string()),
    })?;
    // New ones never get here. An older version of the app may have left some.
    let taken = Taken::of_photo(&bytes);
    let Some(location) = taken.location() else {
        return Err(Error::NoLocation(taken == Taken::Blank));
    };
    let described = photo::describe(&bytes, location)?;
    // Only this notices that the file is damaged.
    if !copies.has_small(&photo.sha256) {
        copies.put_small(&photo.sha256, &photo::thumbnail(&bytes)?);
    }
    if !created.contains(&photo.walk_id) {
        server.create_walk(&photo.walk_id)?;
        created.insert(photo.walk_id.clone());
    }
    server.add_photo(&photo.walk_id, &described)
}
