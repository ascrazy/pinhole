//! Everything slow, on one background thread: saving picked photos, uploading them, and fetching
//! walks and thumbnails. It does one small step at a time, so new commands never wait long.

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs,
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::{Duration, Instant},
};

use osm_companion_api::{Walk, WalkDetail, Walks};
use rune::FileHandle;
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    outbox::{Outbox, Waiting},
    server::{Error, Server},
};

/// How many of the newest walks show a strip of photos on the home screen.
pub const WALKS_WITH_COVERS: usize = 5;

pub enum Command {
    /// Photos the mapper picked for a new or existing walk.
    Add {
        walk_id: String,
        photos: Vec<FileHandle>,
    },
    /// The walk on the screen, if any.
    Show(Option<String>),
    /// The app is visible again.
    Refresh,
}

#[derive(Debug, PartialEq)]
pub enum News {
    Walks(Vec<Walk>),
    Walk(WalkDetail),
    Thumbnail(String, Vec<u8>),
    /// How many photos of each walk wait to be uploaded.
    Waiting(BTreeMap<String, usize>),
    /// Why the server cannot be reached, or None once it can.
    Offline(Option<String>),
    /// Something the mapper should know.
    Notice(String),
}

pub struct Worker {
    server: Server,
    outbox: Outbox,
    cache: PathBuf,
    tell: Box<dyn Fn(News) + Send>,
    waiting: VecDeque<Waiting>,
    created: HashSet<String>,
    shown: Option<String>,
    list_is_old: bool,
    walk_is_old: bool,
    thumbnails: VecDeque<String>,
    told_thumbnails: HashSet<String>,
    duplicates: usize,
    offline: bool,
    pause: Duration,
    retry_at: Option<Instant>,
}

const FIRST_PAUSE: Duration = Duration::from_secs(3);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

impl Worker {
    pub fn new(
        address: &str,
        files: PathBuf,
        cache: PathBuf,
        tell: Box<dyn Fn(News) + Send>,
    ) -> Self {
        Self {
            server: Server::new(address),
            outbox: Outbox::new(files.join("outbox")),
            cache,
            tell,
            waiting: VecDeque::new(),
            created: HashSet::new(),
            shown: None,
            list_is_old: true,
            walk_is_old: false,
            thumbnails: VecDeque::new(),
            told_thumbnails: HashSet::new(),
            duplicates: 0,
            offline: false,
            pause: FIRST_PAUSE,
            retry_at: None,
        }
    }

    /// Runs until the app drops its end of the channel.
    pub fn run(mut self, commands: &Receiver<Command>) {
        // Show what we knew last time while the server is asked.
        if let Some(walks) = self.recall::<Walks>("walks") {
            self.show_walks(walks);
        }
        self.look_in_outbox();
        loop {
            let command = if self.has_work() {
                match self
                    .retry_at
                    .map(|at| at.saturating_duration_since(Instant::now()))
                {
                    Some(wait) if !wait.is_zero() => match commands.recv_timeout(wait) {
                        Ok(command) => Some(command),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    },
                    _ => match commands.try_recv() {
                        Ok(command) => Some(command),
                        Err(TryRecvError::Empty) => None,
                        Err(TryRecvError::Disconnected) => return,
                    },
                }
            } else {
                match commands.recv() {
                    Ok(command) => Some(command),
                    Err(_) => return,
                }
            };
            match command {
                Some(command) => self.obey(command),
                None => self.step(),
            }
        }
    }

    fn has_work(&self) -> bool {
        self.list_is_old
            || self.walk_is_old
            || !self.thumbnails.is_empty()
            || !self.waiting.is_empty()
    }

    fn obey(&mut self, command: Command) {
        match command {
            Command::Add { walk_id, photos } => {
                let mut failed = 0;
                for photo in &photos {
                    let saved = photo
                        .read_bytes()
                        .and_then(|bytes| self.outbox.add(&walk_id, &bytes));
                    failed += usize::from(saved.is_err());
                }
                if failed > 0 {
                    (self.tell)(News::Notice(format!(
                        "{failed} of {} photos could not be read from the phone",
                        photos.len()
                    )));
                }
                self.look_in_outbox();
            }
            Command::Show(walk) => {
                if let Some(detail) = walk
                    .as_ref()
                    .and_then(|id| self.recall::<WalkDetail>(&format!("walk-{id}")))
                {
                    self.show_walk(detail);
                }
                self.walk_is_old = walk.is_some();
                self.shown = walk;
            }
            Command::Refresh => {
                self.list_is_old = true;
                self.walk_is_old = self.shown.is_some();
            }
        }
        self.retry_at = None;
        self.pause = FIRST_PAUSE;
    }

    fn look_in_outbox(&mut self) {
        match self.outbox.waiting() {
            Ok(waiting) => self.waiting = waiting.into(),
            Err(error) => (self.tell)(News::Notice(format!("cannot read waiting photos: {error}"))),
        }
        self.tell_waiting();
    }

    fn tell_waiting(&self) {
        let mut count = BTreeMap::new();
        for photo in &self.waiting {
            *count.entry(photo.walk_id.clone()).or_default() += 1;
        }
        (self.tell)(News::Waiting(count));
    }

    fn step(&mut self) {
        let done = if self.list_is_old {
            self.fetch_walks()
        } else if self.walk_is_old {
            self.fetch_walk()
        } else if let Some(id) = self.thumbnails.front().cloned() {
            self.fetch_thumbnail(id)
        } else {
            self.upload()
        };
        match done {
            Ok(()) => {
                self.pause = FIRST_PAUSE;
                self.retry_at = None;
                if self.offline {
                    self.offline = false;
                    (self.tell)(News::Offline(None));
                }
            }
            Err(Error::Unavailable(why) | Error::Refused(why) | Error::BadPhoto(why)) => {
                self.offline = true;
                (self.tell)(News::Offline(Some(why)));
                self.retry_at = Some(Instant::now() + self.pause);
                self.pause = (self.pause * 2).min(LONGEST_PAUSE);
            }
        }
    }

    fn fetch_walks(&mut self) -> Result<(), Error> {
        let walks = self.server.walks()?;
        self.list_is_old = false;
        self.remember("walks", &walks);
        self.show_walks(walks);
        Ok(())
    }

    fn show_walks(&mut self, walks: Walks) {
        for walk in walks
            .walks
            .iter()
            .filter(|w| w.photo_count > 0)
            .take(WALKS_WITH_COVERS)
        {
            for id in &walk.cover_photo_ids {
                self.want_thumbnail(id);
            }
        }
        (self.tell)(News::Walks(walks.walks));
    }

    fn fetch_walk(&mut self) -> Result<(), Error> {
        let Some(id) = self.shown.clone() else {
            self.walk_is_old = false;
            return Ok(());
        };
        match self.server.walk(&id) {
            Ok(detail) => {
                self.remember(&format!("walk-{id}"), &detail);
                self.show_walk(detail);
            }
            // A new walk is created with its first upload.
            Err(Error::Refused(_)) if self.waiting.iter().any(|photo| photo.walk_id == id) => {}
            Err(error) => return Err(error),
        }
        self.walk_is_old = false;
        Ok(())
    }

    fn show_walk(&mut self, detail: WalkDetail) {
        for photo in detail.tickets.iter().flat_map(|ticket| &ticket.photos) {
            self.want_thumbnail(&photo.id);
        }
        (self.tell)(News::Walk(detail));
    }

    fn want_thumbnail(&mut self, id: &str) {
        if self.told_thumbnails.contains(id) || self.thumbnails.iter().any(|t| t == id) {
            return;
        }
        self.thumbnails.push_back(id.to_owned());
    }

    fn fetch_thumbnail(&mut self, id: String) -> Result<(), Error> {
        let path = self.cache.join(format!("thumbnail-{id}.jpg"));
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => match self.server.thumbnail(&id) {
                Ok(bytes) => {
                    self.write_cache(&path, &bytes);
                    bytes
                }
                Err(Error::Unavailable(why)) => return Err(Error::Unavailable(why)),
                // The photo is gone. The next refresh will say so.
                Err(_) => Vec::new(),
            },
        };
        self.thumbnails.retain(|wanted| *wanted != id);
        self.told_thumbnails.insert(id.clone());
        if !bytes.is_empty() {
            (self.tell)(News::Thumbnail(id, bytes));
        }
        Ok(())
    }

    fn upload(&mut self) -> Result<(), Error> {
        let Some(photo) = self.waiting.front().cloned() else {
            return Ok(());
        };
        let bytes = match fs::read(&photo.path) {
            Ok(bytes) => bytes,
            Err(error) => {
                (self.tell)(News::Notice(format!(
                    "a waiting photo is unreadable: {error}"
                )));
                self.waiting.pop_front();
                self.tell_waiting();
                return Ok(());
            }
        };
        if !self.created.contains(&photo.walk_id) {
            self.server.create_walk(&photo.walk_id)?;
            self.created.insert(photo.walk_id.clone());
        }
        match self.server.add_photo(&photo.walk_id, &bytes) {
            Ok(added) => self.duplicates += usize::from(added.duplicate),
            Err(Error::BadPhoto(why)) => {
                (self.tell)(News::Notice(format!("A photo was not accepted: {why}")));
            }
            Err(error) => return Err(error),
        }
        // Only now is the photo safe on the server, or useless.
        if let Err(error) = self.outbox.remove(&photo) {
            (self.tell)(News::Notice(format!(
                "cannot remove an uploaded photo: {error}"
            )));
        }
        self.waiting.pop_front();
        self.tell_waiting();
        self.list_is_old = true;
        self.walk_is_old = self.shown.as_ref() == Some(&photo.walk_id);
        if self.waiting.is_empty() && self.duplicates > 0 {
            let photos = crate::labels::count(self.duplicates, "photo");
            (self.tell)(News::Notice(format!("Skipped {photos} added before")));
            self.duplicates = 0;
        }
        Ok(())
    }

    fn recall<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let bytes = fs::read(self.cache.join(format!("{name}.json"))).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn remember<T: Serialize>(&self, name: &str, value: &T) {
        if let Ok(bytes) = serde_json::to_vec(value) {
            self.write_cache(&self.cache.join(format!("{name}.json")), &bytes);
        }
    }

    /// Best effort: without a cache, the app only starts more slowly.
    fn write_cache(&self, path: &std::path::Path, bytes: &[u8]) {
        let _ = fs::create_dir_all(&self.cache);
        let partial = path.with_extension("partial");
        if fs::write(&partial, bytes).is_ok() {
            let _ = fs::rename(partial, path);
        }
    }
}
