//! Everything slow, on one background thread: saving picked photos, and fetching walks and
//! thumbnails. It does one small step at a time, so new commands never wait long. Uploads take
//! longer and have a thread of their own.

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    fs,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use osm_companion_api::{AddedPhoto, Place, Sent, Ticket, Walk, WalkDetail, Walks};
use rune::FileHandle;
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    cache,
    map::TileId,
    outbox::{Outbox, Waiting},
    server::{Act, Error, Server},
    thumbnails,
    uploads::Uploads,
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
    /// Fetch a large copy of a photo, by its hash and ID.
    Enlarge { sha256: String, photo_id: String },
    /// Something the mapper decided about a ticket, which they saw at this revision.
    Act {
        ticket_id: String,
        revision: i64,
        act: Act,
    },
    /// Send what is ready in a walk to OpenStreetMap, with this comment.
    Send { walk_id: String, comment: String },
    /// List all places around a ticket's photo.
    Places(String),
    /// Fetch pieces of the map.
    Tiles(Vec<TileId>),
    /// Read the photos of a ticket again after a failure.
    Retry(String),
    /// Whether the app is on the screen.
    Visible(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Waiting,
    Sending,
    Uploaded,
}

/// A photo picked on this phone that the last answer from the server did not include yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPhoto {
    pub walk_id: String,
    pub sha256: String,
    pub captured_local: Option<String>,
    pub status: Status,
}

#[derive(Debug, PartialEq)]
pub enum News {
    /// What the server has, and what it does not have yet, at the same moment.
    Server {
        walks: Vec<Walk>,
        details: Vec<WalkDetail>,
        local: Vec<LocalPhoto>,
    },
    /// A walk as it was the last time.
    Remembered(WalkDetail),
    Local {
        photos: Vec<LocalPhoto>,
        /// The walk whose picked photos are now all in the list.
        added_to: Option<String>,
    },
    /// By the photo's hash.
    Thumbnail(String, Vec<u8>),
    /// By the photo's hash, too.
    Large(String, Vec<u8>),
    /// A ticket after a decision of the mapper was carried out.
    Saved(Ticket),
    /// The server refused a decision about this ticket. The next answer has its real state.
    NotSaved(String),
    /// How sending a walk ended.
    Sent(Result<Sent, String>),
    /// All places around a ticket's photo.
    Places(String, Vec<Place>),
    Tile(TileId, Vec<u8>),
    /// How much of the photo with the status "sending" has been sent, from 0 to 1.
    Progress(f32),
    /// Why the server cannot be reached, or None once it can.
    Offline(Option<String>),
    /// Something the mapper should know.
    Notice(String),
}

pub type Tell = Arc<dyn Fn(News) + Send + Sync>;

pub struct Worker {
    server: Server,
    outbox: Outbox,
    cache: PathBuf,
    tell: Tell,
    waiting: VecDeque<Waiting>,
    local: Vec<LocalPhoto>,
    uploads: Uploads,
    upload_pause: Duration,
    upload_at: Option<Instant>,
    shown: Option<String>,
    refresh: bool,
    visible: bool,
    /// When to ask again while the server is still reading photos.
    ask_again: Option<Instant>,
    /// Large photos to fetch, as hash and photo ID.
    enlarge: VecDeque<(String, String)>,
    /// Decisions to send, in this order, with the ticket and the revision that the mapper saw.
    acts: VecDeque<(String, i64, Act)>,
    /// The latest revision of tickets that this phone changed.
    revisions: HashMap<String, i64>,
    /// The walk to send, with its comment.
    send: Option<(String, String)>,
    /// Tickets whose surroundings to list.
    places: VecDeque<String>,
    tiles: VecDeque<TileId>,
    /// Thumbnails to fetch from the server, as hash and photo ID.
    wanted: VecDeque<(String, String)>,
    /// Hashes of thumbnails that were asked for, here or on the server.
    asked: HashSet<String>,
    duplicates: usize,
    /// Since when the server cannot be reached, and whether the app knows.
    failing: Option<Instant>,
    offline: bool,
    pause: Duration,
    retry_at: Option<Instant>,
}

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
const WHILE_READING: Duration = Duration::from_secs(2);
/// A phone that wakes up needs a moment to find its network. That is no news.
const SOON: Duration = Duration::from_millis(2500);
/// How often to look after the upload.
const TICK: Duration = Duration::from_millis(150);

impl Worker {
    pub fn new(address: &str, files: PathBuf, cache: PathBuf, tell: Tell) -> Self {
        Self {
            server: Server::new(address),
            outbox: Outbox::new(files.join("outbox")),
            cache,
            tell,
            waiting: VecDeque::new(),
            local: Vec::new(),
            uploads: Uploads::start(address),
            upload_pause: FIRST_PAUSE,
            upload_at: None,
            shown: None,
            refresh: true,
            visible: true,
            ask_again: None,
            enlarge: VecDeque::new(),
            acts: VecDeque::new(),
            revisions: HashMap::new(),
            send: None,
            places: VecDeque::new(),
            tiles: VecDeque::new(),
            wanted: VecDeque::new(),
            asked: HashSet::new(),
            duplicates: 0,
            failing: None,
            offline: false,
            pause: FIRST_PAUSE,
            retry_at: None,
        }
    }

    /// Runs until the app drops its end of the channel.
    pub fn run(mut self, commands: &Receiver<Command>) {
        self.look_in_outbox(None);
        // Show what we knew last time while the server is asked.
        if let Some(Walks { walks }) = self.recall("walks") {
            self.show(walks, Vec::new());
        }
        loop {
            self.look_after_uploads();
            let command = match self.wait() {
                Some(wait) => match commands.recv_timeout(wait) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match commands.recv() {
                    Ok(command) => Some(command),
                    Err(_) => return,
                },
            };
            let is_due = |at: Option<Instant>| at.is_none_or(|at| at <= Instant::now());
            match command {
                Some(command) => self.obey(command),
                None if self.has_work() => {
                    if is_due(self.retry_at) {
                        self.step();
                    }
                }
                None => self.refresh |= self.ask_again.is_some() && is_due(self.ask_again),
            }
        }
    }

    /// How long nothing has to be done. None if that is until the next command.
    fn wait(&self) -> Option<Duration> {
        let until = |at: Option<Instant>| {
            at.map_or(Duration::ZERO, |at| {
                at.saturating_duration_since(Instant::now())
            })
        };
        let work = if self.has_work() {
            Some(until(self.retry_at))
        } else {
            self.ask_again.map(|at| until(Some(at)))
        };
        let upload = if self.uploads.current.is_some() {
            Some(TICK)
        } else {
            (!self.waiting.is_empty()).then(|| until(self.upload_at))
        };
        work.into_iter().chain(upload).min()
    }

    /// Starts the next upload, and tells how the last one went.
    fn look_after_uploads(&mut self) {
        if let Some((photo, result)) = self.uploads.finished() {
            self.uploaded(&photo, result);
        } else if self.uploads.current.is_some() {
            (self.tell)(News::Progress(self.uploads.progress()));
        }
        let is_due = self.upload_at.is_none_or(|at| at <= Instant::now());
        if self.uploads.current.is_none()
            && is_due
            && let Some(photo) = self.waiting.front().cloned()
        {
            (self.tell)(News::Progress(0.0));
            self.set_status(&photo, Status::Sending);
            self.uploads.send(photo);
        }
    }

    fn has_work(&self) -> bool {
        self.refresh
            || !self.enlarge.is_empty()
            || !self.acts.is_empty()
            || self.send.is_some()
            || !self.places.is_empty()
            || !self.tiles.is_empty()
            || !self.wanted.is_empty()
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
                    self.notice(format!(
                        "{failed} of {} photos could not be read from the phone",
                        photos.len()
                    ));
                }
                self.look_in_outbox(Some(walk_id));
            }
            Command::Show(walk) => {
                if let Some(id) = &walk {
                    if let Some(detail) = self.recall::<WalkDetail>(&format!("walk-{id}")) {
                        self.want_thumbnails(std::slice::from_ref(&detail));
                        (self.tell)(News::Remembered(detail));
                    }
                    self.refresh = true;
                }
                self.shown = walk;
            }
            Command::Enlarge { sha256, photo_id } => match fs::read(self.large_path(&sha256)) {
                Ok(bytes) => (self.tell)(News::Large(sha256, bytes)),
                Err(_) => self.enlarge.push_back((sha256, photo_id)),
            },
            Command::Act {
                ticket_id,
                revision,
                act,
            } => self.acts.push_back((ticket_id, revision, act)),
            Command::Send { walk_id, comment } => self.send = Some((walk_id, comment)),
            Command::Places(ticket_id) => self.places.push_back(ticket_id),
            // Those of an earlier view are not needed any more.
            Command::Tiles(tiles) => self.tiles = tiles.into(),
            Command::Retry(ticket_id) => {
                if let Err(error) = self.server.retry(&ticket_id) {
                    self.notice(error.to_string());
                }
                self.refresh = true;
            }
            Command::Visible(visible) => {
                self.visible = visible;
                self.refresh |= visible;
                self.ask_again = None;
            }
        }
        self.retry_at = None;
        self.pause = FIRST_PAUSE;
        self.upload_at = None;
        self.upload_pause = FIRST_PAUSE;
    }

    fn notice(&self, text: String) {
        (self.tell)(News::Notice(text));
    }

    /// Finds photos that are not in the queue yet: new ones, or those from before a restart.
    fn look_in_outbox(&mut self, added_to: Option<String>) {
        let waiting = match self.outbox.waiting() {
            Ok(waiting) => waiting,
            Err(error) => {
                self.notice(format!("cannot read waiting photos: {error}"));
                return;
            }
        };
        let same = |a: &LocalPhoto, b: &Waiting| a.walk_id == b.walk_id && a.sha256 == b.sha256;
        for photo in &waiting {
            // A photo picked again after its upload starts over; the server will recognise it.
            self.local
                .retain(|known| !(known.status == Status::Uploaded && same(known, photo)));
            if !self.local.iter().any(|known| same(known, photo)) {
                self.local.push(LocalPhoto {
                    walk_id: photo.walk_id.clone(),
                    sha256: photo.sha256.clone(),
                    captured_local: photo.captured_local.clone(),
                    status: Status::Waiting,
                });
            }
        }
        let new: Vec<_> = waiting
            .iter()
            .filter(|photo| self.asked.insert(photo.sha256.clone()))
            .cloned()
            .collect();
        self.waiting = waiting.into();
        self.tell_local(added_to);
        thumbnails::make(new, &self.cache, &self.tell);
    }

    fn tell_local(&self, added_to: Option<String>) {
        (self.tell)(News::Local {
            photos: self.local.clone(),
            added_to,
        });
    }

    fn step(&mut self) {
        let done = if let Some((ticket_id, revision, act)) = self.acts.front().cloned() {
            self.act(ticket_id, revision, &act)
        } else if let Some((walk_id, comment)) = self.send.take() {
            // Every decision has reached the server by now. This is never repeated by itself: the
            // mapper sees the result, and the server finds out what became of a lost attempt.
            let sent = self.server.send_walk(&walk_id, &comment);
            (self.tell)(News::Sent(sent.map_err(|error| error.to_string())));
            self.refresh = true;
            Ok(())
        } else if let Some((sha256, photo_id)) = self.enlarge.front().cloned() {
            self.fetch_large(sha256, &photo_id)
        } else if let Some(ticket_id) = self.places.front().cloned() {
            self.fetch_places(ticket_id)
        } else if let Some(tile) = self.tiles.front().copied() {
            self.fetch_tile(tile)
        } else if self.refresh {
            self.ask_server()
        } else if let Some((sha256, photo_id)) = self.wanted.front().cloned() {
            self.fetch_thumbnail(&sha256, &photo_id)
        } else {
            Ok(())
        };
        match done {
            Ok(()) => {
                self.pause = FIRST_PAUSE;
                self.retry_at = None;
                self.is_reachable();
            }
            Err(error) => {
                self.is_failing(&error);
                self.retry_at = Some(Instant::now() + self.pause);
                self.pause = (self.pause * 2).min(LONGEST_PAUSE);
            }
        }
    }

    fn is_reachable(&mut self) {
        self.failing = None;
        if std::mem::take(&mut self.offline) {
            (self.tell)(News::Offline(None));
        }
    }

    /// Tells it only after a while, since most failures are over a moment later.
    fn is_failing(&mut self, error: &Error) {
        let since = *self.failing.get_or_insert_with(Instant::now);
        if since.elapsed() >= SOON {
            self.offline = true;
            (self.tell)(News::Offline(Some(error.to_string())));
        }
    }

    fn ask_server(&mut self) -> Result<(), Error> {
        // Everything uploaded by now is part of the answers.
        let uploaded = |photo: &LocalPhoto| photo.status == Status::Uploaded;
        let mut ids: BTreeSet<_> = self
            .local
            .iter()
            .filter(|photo| uploaded(photo))
            .map(|photo| photo.walk_id.clone())
            .collect();
        ids.extend(self.shown.clone());
        let walks = self.server.walks()?;
        let mut details = Vec::new();
        for id in &ids {
            match self.server.walk(id) {
                Ok(detail) => details.push(detail),
                // A new walk is created with its first upload.
                Err(Error::Refused(_)) => {}
                Err(error) => return Err(error),
            }
        }
        self.refresh = false;
        let reading = walks.walks.iter().any(|walk| walk.unread_count > 0);
        self.ask_again = (reading && self.visible).then(|| Instant::now() + WHILE_READING);
        self.local.retain(|photo| !uploaded(photo));
        self.remember("walks", &walks);
        for detail in &details {
            self.remember(&format!("walk-{}", detail.walk.id), detail);
        }
        self.show(walks.walks, details);
        Ok(())
    }

    fn show(&mut self, walks: Vec<Walk>, details: Vec<WalkDetail>) {
        for walk in walks
            .iter()
            .filter(|walk| walk.photo_count > 0)
            .take(WALKS_WITH_COVERS)
        {
            for cover in &walk.covers {
                self.want_thumbnail(&cover.sha256, &cover.id);
            }
        }
        self.want_thumbnails(&details);
        (self.tell)(News::Server {
            walks,
            details,
            local: self.local.clone(),
        });
    }

    fn want_thumbnails(&mut self, details: &[WalkDetail]) {
        let tickets = details.iter().flat_map(|detail| &detail.tickets);
        for photo in tickets.flat_map(|ticket| &ticket.photos) {
            self.want_thumbnail(&photo.sha256, &photo.id);
        }
    }

    fn want_thumbnail(&mut self, sha256: &str, photo_id: &str) {
        if !self.asked.insert(sha256.to_owned()) {
            return;
        }
        // What this phone has already does not wait for the server.
        match fs::read(thumbnails::path(&self.cache, sha256)) {
            Ok(bytes) => (self.tell)(News::Thumbnail(sha256.to_owned(), bytes)),
            Err(_) => self
                .wanted
                .push_back((sha256.to_owned(), photo_id.to_owned())),
        }
    }

    fn large_path(&self, sha256: &str) -> PathBuf {
        self.cache.join(format!("large-{sha256}.jpg"))
    }

    fn fetch_thumbnail(&mut self, sha256: &str, photo_id: &str) -> Result<(), Error> {
        let bytes = match self.server.thumbnail(photo_id) {
            Err(Error::Unavailable(why)) => return Err(Error::Unavailable(why)),
            // Without an answer, the photo is gone. The next answer will say so.
            bytes => bytes.unwrap_or_default(),
        };
        self.wanted.pop_front();
        if !bytes.is_empty() {
            cache::write(&thumbnails::path(&self.cache, sha256), &bytes);
            (self.tell)(News::Thumbnail(sha256.to_owned(), bytes));
        }
        Ok(())
    }

    fn fetch_large(&mut self, sha256: String, photo_id: &str) -> Result<(), Error> {
        let bytes = match self.server.large(photo_id) {
            Err(Error::Unavailable(why)) => return Err(Error::Unavailable(why)),
            // Without an answer, the thumbnail stays on the screen instead.
            bytes => bytes.unwrap_or_default(),
        };
        self.enlarge.pop_front();
        if !bytes.is_empty() {
            cache::write(&self.large_path(&sha256), &bytes);
            (self.tell)(News::Large(sha256, bytes));
        }
        Ok(())
    }

    fn act(&mut self, ticket_id: String, seen: i64, act: &Act) -> Result<(), Error> {
        // Several quick decisions were all made at the first one's revision.
        let revision = self
            .revisions
            .get(&ticket_id)
            .map_or(seen, |own| seen.max(*own));
        let answer = match self.server.act(&ticket_id, revision, act) {
            Err(Error::Unavailable(why)) => return Err(Error::Unavailable(why)),
            answer => answer,
        };
        self.acts.pop_front();
        match answer {
            Ok(ticket) => {
                self.revisions.insert(ticket_id, ticket.revision);
                (self.tell)(News::Saved(ticket));
            }
            Err(error) => {
                self.notice(format!("Not saved: {error}"));
                (self.tell)(News::NotSaved(ticket_id));
                self.refresh = true;
            }
        }
        // The numbers on the other screens changed too.
        self.refresh |= self.acts.is_empty();
        Ok(())
    }

    fn fetch_places(&mut self, ticket_id: String) -> Result<(), Error> {
        let found = match self.server.places(&ticket_id) {
            Err(Error::Unavailable(why)) => return Err(Error::Unavailable(why)),
            found => found.unwrap_or_default(),
        };
        self.places.pop_front();
        (self.tell)(News::Places(ticket_id, found.places));
        Ok(())
    }

    fn fetch_tile(&mut self, tile: TileId) -> Result<(), Error> {
        let bytes = match self.server.tile(tile) {
            Err(Error::Unavailable(why)) => return Err(Error::Unavailable(why)),
            bytes => bytes.unwrap_or_default(),
        };
        self.tiles.pop_front();
        if !bytes.is_empty() {
            (self.tell)(News::Tile(tile, bytes));
        }
        Ok(())
    }

    fn set_status(&mut self, photo: &Waiting, status: Status) {
        for known in &mut self.local {
            if known.walk_id == photo.walk_id && known.sha256 == photo.sha256 {
                known.status = status;
            }
        }
        self.tell_local(None);
    }

    fn uploaded(&mut self, photo: &Waiting, result: Result<AddedPhoto, Error>) {
        match result {
            Ok(added) => {
                self.is_reachable();
                self.duplicates += usize::from(added.duplicate);
                self.set_status(photo, Status::Uploaded);
                // Usually made from the original already.
                if !thumbnails::path(&self.cache, &photo.sha256).exists() {
                    self.wanted
                        .push_back((photo.sha256.clone(), added.photo_id));
                }
            }
            Err(Error::BadPhoto(why)) => {
                self.notice(format!("A photo was not accepted: {why}"));
                self.local.retain(|known| known.sha256 != photo.sha256);
                self.tell_local(None);
            }
            Err(error) => {
                self.set_status(photo, Status::Waiting);
                self.is_failing(&error);
                self.upload_at = Some(Instant::now() + self.upload_pause);
                self.upload_pause = (self.upload_pause * 2).min(LONGEST_PAUSE);
                return;
            }
        }
        self.upload_at = None;
        self.upload_pause = FIRST_PAUSE;
        // Only now is the photo safe on the server, or useless.
        if let Err(error) = self.outbox.remove(photo) {
            self.notice(format!("cannot remove an uploaded photo: {error}"));
        }
        self.waiting.retain(|known| known != photo);
        // Its result comes soon, and nobody should have to wait for the other photos.
        self.refresh = true;
        if self.waiting.is_empty() && self.duplicates > 0 {
            let photos = crate::labels::count(self.duplicates, "photo");
            self.notice(format!("Skipped {photos} added before"));
            self.duplicates = 0;
        }
    }

    fn recall<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let bytes = fs::read(self.cache.join(format!("{name}.json"))).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn remember<T: Serialize>(&self, name: &str, value: &T) {
        if let Ok(bytes) = serde_json::to_vec(value) {
            cache::write(&self.cache.join(format!("{name}.json")), &bytes);
        }
    }
}
