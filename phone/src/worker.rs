//! Everything slow, on one background thread: saving picked photos, and fetching walks and
//! thumbnails. It does one small step at a time, so new commands never wait long. What takes longer has
//! threads of its own.

use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use pinhole_api::{
    Account, AddedPhoto, Edits, Location, Places, ReadingState, SignedIn, Taken, Ticket,
    TicketState, Walk, WalkDetail, Walks,
};
use rune::{FileHandle, credentials::Credentials};
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    adding::Adding,
    ahead::{self, Ahead, Found, Job},
    ai::{Ai, Choice},
    answers::Answers,
    background::Transfer,
    cache,
    card_map::Quiet,
    chatgpt::{self, ChatGpt},
    decisions::{Decided, Decisions},
    edits::{Answer, Wish},
    map::{Piece, TileId},
    outbox::{Outbox, Waiting},
    photos::{Here, Photos},
    reading::Reading,
    server::{Error, Server},
    session::{self, Proof, Trouble, read_dev_link, read_link},
    thumbnails,
    tile_queue::TileQueue,
};

pub enum Command {
    /// Photos the mapper picked for a new or existing walk.
    Add {
        walk_id: String,
        photos: Vec<FileHandle>,
    },
    /// The walk whose photo an edit led to, if one is open.
    Show(Option<String>),
    /// Get small photos of this mapper, as hash and, if the server has the picture, photo ID.
    Thumbnails {
        osm_id: i64,
        photos: Vec<(String, Option<String>)>,
    },
    /// Get a large copy of a photo, by its hash and, if the server has the picture, its ID.
    Enlarge {
        sha256: String,
        photo_id: Option<String>,
    },
    /// Something the mapper decided. It is saved before anything else happens with it.
    Act(Decided),
    /// The same, but it is not sent yet, because the mapper can still take it back. If the app is
    /// closed before that, it is sent after the next start.
    Hold(Decided),
    /// The time to take it back is over.
    Release(Decided),
    /// The mapper took it back, so it must never be sent.
    TakeBack(Decided),
    /// The mapper confirmed what publishing means, so this phone does not ask again.
    KnowsPublishing,
    /// The mapper answered the offer to show the progress in a notification, or left it alone, so this
    /// phone does not make it again.
    EndOffer,
    /// List all places around a ticket's photo, which was taken here.
    Places {
        ticket_id: String,
        at: Option<Location>,
    },
    /// Fetch pieces of the map.
    Tiles(Vec<Piece>),
    /// All that the pages about the mapper's edits want now, most urgent first.
    Edits(Vec<Wish>),
    /// Read the photos of a ticket again after a failure.
    Retry(String),
    /// Whether the app is on the screen.
    Visible(bool),
    SignIn,
    /// The browser opened the app with this address.
    Return(String),
    SignOut,
    DeleteAccount,
    /// Connect the mapper's ChatGPT plan, perhaps with another account of theirs than before.
    ConnectPlan {
        another: bool,
    },
    /// Do not wait for the browser any more.
    GiveUpPlan,
    DisconnectPlan,
    /// Use the plan again, whatever was wrong with it.
    TryPlanAgain,
    /// Which AIs to use, and in which order.
    ChooseAi(Choice),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Only this phone knows of it.
    Waiting,
    Added,
}

/// A photo picked on this phone that the last answer from the server did not include yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPhoto {
    pub walk_id: String,
    pub sha256: String,
    pub captured_local: Option<String>,
    pub status: Status,
}

/// Photos that nobody could find on the map, because they do not say where they were taken.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut {
    pub photos: usize,
    /// Those that have only zeros instead, which is how Android hides it.
    pub blank: usize,
}

impl LeftOut {
    pub fn add(&mut self, more: Self) {
        self.photos += more.photos;
        self.blank += more.blank;
    }

    fn one(is_blank: bool) -> Self {
        Self {
            photos: 1,
            blank: usize::from(is_blank),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum News {
    /// What the server has, and what it does not have yet, at the same moment.
    Server {
        /// None if this is what the phone remembers.
        account: Option<Account>,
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
    /// These are not added, and not kept either.
    LeftOut(LeftOut),
    /// By the photo's hash.
    Thumbnail(String, Vec<u8>),
    /// By the photo's hash, too, with the file that has it.
    Large(String, PathBuf, Vec<u8>),
    /// Which photos this phone has.
    Here(Here),
    /// A walk that was fetched before anyone asked for it.
    Fetched(WalkDetail),
    /// What the mapper decided before the app was closed and the server has not confirmed yet.
    Unsent(Vec<Decided>),
    /// The decision with this ID is not saved any more.
    TakenBack(String),
    /// A ticket after a decision of the mapper was carried out.
    Saved(Box<Ticket>),
    /// A ticket is gone, as the mapper wanted.
    Removed(String),
    /// The server refused a decision about this ticket. The next answer has its real state.
    NotSaved(String),
    /// All places and houses around a ticket's photo.
    Places(String, Places),
    Tile(TileId, Vec<u8>),
    QuietTile(TileId, Quiet),
    /// The newest edits as they were the last time.
    RememberedEdits(Edits),
    Edits(Wish, Answer),
    /// Why the server cannot be reached, or None once it can.
    Offline(Option<String>),
    /// Something the mapper should know.
    Notice(String),
    /// The page on which signing in goes on.
    Browse(String),
    /// What there is to say about the mapper's ChatGPT plan.
    Plan(chatgpt::View),
    /// Which AIs they use.
    Ai(Choice),
    /// Someone on this phone has confirmed what publishing means.
    KnowsPublishing,
    /// This phone has not offered yet to show the progress in a notification.
    MayOffer,
    /// The server only works with newer versions of the app. Photos wait until the update.
    TooOld,
    /// Who is signed in now.
    SignedIn {
        name: String,
        osm_id: i64,
    },
    /// Nobody is, perhaps because something went wrong.
    SignedOut(Option<Trouble>),
}

/// Whether the mapper's AI budget is not enough for another photo.
pub fn is_used_up(account: &Account) -> bool {
    account.photos_left == Some(0)
}

pub type Tell = Arc<dyn Fn(News) + Send + Sync>;

/// What stays the same whoever is signed in.
#[derive(Clone)]
pub struct Home {
    pub address: String,
    /// Private folders for what has to last, and for what can be made again.
    pub files: PathBuf,
    pub cache: PathBuf,
    pub credentials: Credentials,
    pub tell: Tell,
    /// Where Android learns that there is something to do.
    pub transfer: Arc<Transfer>,
    pub chatgpt: Arc<ChatGpt>,
}

pub struct Worker {
    home: Home,
    session: Option<SignedIn>,
    /// Whether only an update of the app helps. The server is left alone until then.
    too_old: bool,
    /// The code from the browser, until there is a session for it.
    code: Option<String>,
    server: Server,
    outbox: Outbox,
    photos: Photos,
    cache: PathBuf,
    tell: Tell,
    waiting: VecDeque<Waiting>,
    local: Vec<LocalPhoto>,
    adding: Adding,
    reading: Reading,
    add_pause: Duration,
    add_at: Option<Instant>,
    shown: Option<String>,
    refresh: bool,
    visible: bool,
    /// When to ask again while the server still has something to read or to send.
    ask_again: Option<Instant>,
    /// Large photos to fetch, as hash and photo ID.
    enlarge: VecDeque<(String, String)>,
    decisions: Decisions,
    /// Decisions to send, in this order. All of them are saved.
    acts: VecDeque<Decided>,
    /// The latest revision of tickets that this phone changed.
    revisions: HashMap<String, i64>,
    /// The IDs of decisions that the server refused, and of those that built on them.
    refused: HashSet<String>,
    /// Whose account was deleted a moment ago.
    deleted: Option<i64>,
    /// Tickets whose surroundings to list, and where their photos were taken.
    places: VecDeque<(String, Option<Location>)>,
    /// The walks as the server listed them the last time.
    walks: Vec<Walk>,
    /// The same walks as they were when the phone got their photos, by ID.
    known: HashMap<String, Walk>,
    ahead: Ahead,
    /// Large copies that the mapper waits for, although they are only being fetched ahead.
    awaited: HashSet<String>,
    /// As the app knows it.
    here: Here,
    /// The walks when the photos on this phone were last compared with them. None if the list is from before
    /// the last photo was added, or not from the server at all.
    swept: Option<Vec<Walk>>,
    is_fresh: bool,
    /// How many decisions the server has answered. What was asked before that may be out of date.
    answers: u64,
    /// The same when something was fetched ahead.
    answers_then: u64,
    tiles: TileQueue,
    wishes: VecDeque<Wish>,
    /// Thumbnails to fetch from the server, as hash and photo ID.
    wanted: VecDeque<(String, String)>,
    /// Hashes of picked photos whose thumbnails were made.
    asked: HashSet<String>,
    duplicates: usize,
    /// Since when the server cannot be reached, and whether the app knows.
    failing: Option<Instant>,
    offline: bool,
    pause: Duration,
    retry_at: Option<Instant>,
    /// The mapper's ChatGPT plan as the app shows it, and what [`ChatGpt::changes`] said then.
    plan: chatgpt::View,
    plan_changes: Option<u64>,
    ai: Choice,
}

/// An empty file that is there once someone has confirmed what publishing means. It is about the
/// phone, so it is in nobody's folder.
fn knows_publishing(files: &Path) -> PathBuf {
    files.join("knows-publishing")
}

/// The same for the offer to show the progress in a notification, once that is over.
fn was_offered(files: &Path) -> PathBuf {
    files.join("was-offered-progress")
}

/// Saves decisions at once, and passes all commands on in the same order. Nothing here waits for the
/// network.
///
/// Small photos that this phone has are shown at once, because they come while the mapper scrolls.
fn keep(
    files: &Path,
    cache: &Path,
    commands: &Receiver<Command>,
    next: &Sender<Command>,
    tell: &Tell,
    transfer: &Transfer,
) {
    let photos_of = |osm_id| {
        let own = session::folder(osm_id);
        Photos::new(&files.join(&own), &cache.join(&own))
    };
    for mut command in commands {
        let mut taken_back = None;
        match &mut command {
            Command::Thumbnails { osm_id, photos } => {
                let all = photos_of(*osm_id);
                photos.retain(|(sha256, _)| {
                    let small = all.small(sha256);
                    let is_missing = small.is_none();
                    if let Some(small) = small {
                        tell(News::Thumbnail(sha256.clone(), small));
                    }
                    is_missing
                });
                if photos.is_empty() {
                    continue;
                }
            }
            Command::Act(decided) | Command::Hold(decided) => {
                let saved = Decisions::new(files, decided.osm_id).save(decided);
                if let Err(error) = saved {
                    let text = format!("Keep the app open, this phone cannot save: {error}");
                    tell(News::Notice(text));
                }
            }
            Command::TakeBack(decided) => {
                let removed = Decisions::new(files, decided.osm_id).remove(decided);
                if let Err(error) = removed {
                    tell(News::Notice(format!(
                        "cannot take it back for good: {error}"
                    )));
                }
                taken_back = Some(decided.id.clone());
            }
            // The mapper may leave the app before the worker gets to it.
            Command::Add { photos, .. } => transfer.picked(photos.len()),
            // Without the file, the app only asks once more.
            Command::KnowsPublishing => cache::write(&knows_publishing(files), &[]),
            Command::EndOffer => cache::write(&was_offered(files), &[]),
            _ => {}
        }
        if next.send(command).is_err() {
            return;
        }
        if let Some(id) = taken_back {
            tell(News::TakenBack(id));
        }
    }
}

/// An answer that the mapper has to hear of, also if it is a refusal. Everything else is an error,
/// after which the worker tries again.
fn told<T>(answer: Result<T, Error>) -> Result<Result<T, String>, Error> {
    match answer {
        Err(error) if error.is_general() => Err(error),
        answer => Ok(answer.map_err(|error| error.to_string())),
    }
}

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
const WHILE_BUSY: Duration = Duration::from_secs(2);
/// The server tries again to send what it could not, but not all the time.
const WHILE_STUCK: Duration = Duration::from_secs(15);
/// A phone that wakes up needs a moment to find its network. That is no news.
const SOON: Duration = Duration::from_millis(2500);
/// How often to look what the other threads have done.
const TICK: Duration = Duration::from_millis(150);

impl Worker {
    /// Everyone who signs in on this phone has folders of their own.
    pub fn new(home: Home, session: Option<SignedIn>) -> Self {
        let token = session.as_ref().map(|session| session.token.as_str());
        let osm_id = session.as_ref().map(|session| session.osm_id);
        let own = osm_id.map_or_else(|| "nobody".into(), session::folder);
        let outbox = Outbox::new(home.files.join(&own).join("outbox"));
        let cache = home.cache.join(&own);
        let photos = Photos::new(&home.files.join(&own), &cache);
        Self {
            server: Server::new(&home.address, token),
            cache,
            tell: Arc::clone(&home.tell),
            code: None,
            too_old: false,
            waiting: VecDeque::new(),
            local: Vec::new(),
            adding: Adding::start(&home.address, token, &photos),
            reading: Reading::start(&home, session.as_ref(), &photos),
            photos,
            add_pause: FIRST_PAUSE,
            add_at: None,
            shown: None,
            refresh: session.is_some(),
            visible: true,
            ask_again: None,
            enlarge: VecDeque::new(),
            // OpenStreetMap has nobody with the number 0.
            decisions: Decisions::new(&home.files, osm_id.unwrap_or_default()),
            acts: VecDeque::new(),
            revisions: HashMap::new(),
            refused: HashSet::new(),
            deleted: None,
            places: VecDeque::new(),
            walks: Vec::new(),
            known: HashMap::new(),
            ahead: Ahead::start(&home.address, token),
            awaited: HashSet::new(),
            here: Here::default(),
            swept: None,
            is_fresh: false,
            answers: 0,
            answers_then: 0,
            tiles: TileQueue::default(),
            wishes: VecDeque::new(),
            wanted: VecDeque::new(),
            asked: HashSet::new(),
            duplicates: 0,
            failing: None,
            offline: false,
            pause: FIRST_PAUSE,
            outbox,
            retry_at: None,
            plan: chatgpt::View::default(),
            plan_changes: None,
            ai: osm_id.map_or_else(Choice::default, |id| Choice::load(&home.files, id)),
            home,
            session,
        }
    }

    /// Runs until the app drops its end of the channel. All commands go through this thread, which
    /// saves decisions at once, and then on to another one, which can take long for each of them.
    pub fn run(home: Home, commands: &Receiver<Command>) {
        let (saved, next) = channel();
        let (files, tell) = (home.files.clone(), Arc::clone(&home.tell));
        let cache = home.cache.clone();
        let transfer = Arc::clone(&home.transfer);
        if knows_publishing(&files).exists() {
            tell(News::KnowsPublishing);
        }
        if !was_offered(&files).exists() {
            tell(News::MayOffer);
        }
        let worker = thread::spawn(move || Self::start(home, &next));
        keep(&files, &cache, commands, &saved, &tell, &transfer);
        drop(saved);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "fails only if it panicked, which Rust has reported already"
        )]
        let _ = worker.join();
        transfer.end();
    }

    fn start(home: Home, commands: &Receiver<Command>) {
        let session = session::load(&home.credentials).unwrap_or_else(|error| {
            (home.tell)(News::Notice(format!(
                "cannot read who is signed in: {error}"
            )));
            None
        });
        let mut worker = Self::new(home, session);
        worker.enter(None);
        worker.work(commands);
    }

    /// Tells who is signed in, and shows what we knew last time while the server is asked.
    fn enter(&mut self, trouble: Option<Trouble>) {
        let Some(session) = &self.session else {
            (self.tell)(News::SignedOut(trouble));
            return;
        };
        (self.tell)(News::SignedIn {
            name: session.name.clone(),
            osm_id: session.osm_id,
        });
        (self.tell)(News::Ai(self.ai));
        self.move_in();
        self.photos.take_old();
        self.look_for_decisions();
        self.look_in_outbox(None);
        if let Some(Walks { walks, .. }) = self.recall("walks") {
            self.walks.clone_from(&walks);
            // Until the server says it. Without a connection, Android starts the app's work again later.
            let unread: u32 = walks.iter().map(|walk| walk.unread_count).sum();
            self.home.transfer.reads(unread as usize, true);
            let details: Vec<WalkDetail> = walks
                .iter()
                .filter_map(|walk| self.recall(&ahead::walk_name(&walk.id)))
                .collect();
            for detail in &details {
                self.known
                    .insert(detail.walk.id.clone(), detail.walk.clone());
            }
            self.show(None, walks, details);
            self.plan_ahead();
        }
    }

    /// Finds what the server has not confirmed before the app was closed or the mapper signed out.
    fn look_for_decisions(&mut self) {
        let (waiting, lost) = match self.decisions.waiting() {
            Ok(found) => found,
            Err(error) => {
                self.notice(format!("cannot read what you decided: {error}"));
                return;
            }
        };
        if lost > 0 {
            let lost = crate::labels::count(lost, "decision");
            self.notice(format!("Not saved: {lost} could not be read"));
        }
        self.revisions = self.decisions.revisions(&waiting);
        self.acts = waiting.clone().into();
        (self.tell)(News::Unsent(waiting));
    }

    /// Before there were accounts, everything was in the folders themselves. It belongs to the
    /// first one who signs in, and what can be fetched again is deleted.
    fn move_in(&self) {
        let old = self.home.files.join("outbox");
        let new = self.outbox.folder();
        if old.exists() && !new.exists() {
            let moved = new
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::rename(&old, new));
            if let Err(error) = moved {
                self.notice(format!("cannot move waiting photos: {error}"));
            }
        }
        for entry in fs::read_dir(&self.home.cache)
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_ours = ["thumbnail-", "large-", "walk"]
                .iter()
                .any(|start| name.starts_with(start));
            if is_ours && entry.path().is_file() {
                #[expect(clippy::let_underscore_must_use, reason = "it only takes up space")]
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// Starts over with someone else, or nobody. Photos and decisions that wait stay in their owner's
    /// folder.
    fn change_session(&mut self, session: Option<SignedIn>, trouble: Option<Trouble>) {
        let (visible, deleted) = (self.visible, self.deleted);
        self.home.chatgpt.give_up();
        self.home.transfer.reads(0, true);
        *self = Self::new(self.home.clone(), session);
        self.visible = visible;
        self.deleted = deleted.filter(|_| self.session.is_none());
        self.enter(trouble);
    }

    /// Everything that is left to do waits for a newer app. Photos are safe.
    fn wait_for_update(&mut self) {
        self.too_old = true;
        self.ask_again = None;
        (self.tell)(News::TooOld);
    }

    fn signed_out(&mut self) {
        session::forget(&self.home.credentials);
        self.change_session(None, None);
    }

    fn proof(&self) -> Proof {
        Proof::new(&self.home.files)
    }

    fn sign_in(&self) {
        match self.proof().start() {
            Ok(challenge) => (self.tell)(News::Browse(self.server.sign_in_page(&challenge))),
            Err(error) => self.notice(format!("cannot start signing in: {error}")),
        }
    }

    /// For development only, see [`read_dev_link`].
    fn use_dev_session(&mut self, token: &str) {
        let answer = Server::new(&self.home.address, Some(token)).walks();
        let Some(account) = answer.ok().and_then(|walks| walks.account) else {
            return self.sign_in_failed(Trouble::Failed("the session is not valid".into()));
        };
        let session = SignedIn {
            token: token.to_owned(),
            osm_id: account.osm_id,
            name: account.name,
        };
        if let Err(error) = session::save(&self.home.credentials, &session) {
            self.notice(format!("cannot keep the session: {error}"));
        }
        self.change_session(Some(session), None);
    }

    fn sign_in_failed(&self, trouble: Trouble) {
        if self.session.is_none() {
            (self.tell)(News::SignedOut(Some(trouble)));
        } else if let Trouble::NotInvited(name) = trouble {
            self.notice(format!("{name} is not invited"));
        } else {
            self.notice("You were not signed in again".into());
        }
    }

    /// Exchanges the code from the browser for a session.
    fn finish_sign_in(&mut self, code: &str) -> Result<(), Error> {
        let secret = self.proof().secret().unwrap_or_default();
        let answer = match self.server.finish_sign_in(code, &secret) {
            Err(error) if error.is_general() => return Err(error),
            answer => answer,
        };
        self.code = None;
        self.proof().end();
        let session = match answer {
            Ok(session) => session,
            Err(_) => {
                self.sign_in_failed(Trouble::Expired);
                return Ok(());
            }
        };
        if let Some(old) = &self.session {
            // The plan of someone who does not use this phone any more has no business on it.
            if old.osm_id != session.osm_id {
                self.disconnect_plan(old.osm_id);
            }
            self.send_acts();
            #[expect(
                clippy::let_underscore_must_use,
                reason = "nobody will use the old one again"
            )]
            let _ = self.server.sign_out();
        }
        if let Err(error) = session::save(&self.home.credentials, &session) {
            self.notice(format!("You have to sign in again next time: {error}"));
        }
        self.change_session(Some(session), None);
        Ok(())
    }

    /// What the mapper decided a moment ago still counts when they leave. What cannot be sent now
    /// waits until they sign in again.
    fn send_acts(&mut self) {
        while let Some(decided) = self.acts.front().cloned() {
            if self.act(&decided).is_err() {
                break;
            }
        }
    }

    fn sign_out(&mut self) {
        if let Some(session) = &self.session {
            self.disconnect_plan(session.osm_id);
        }
        self.send_acts();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "without a connection, the session ends by itself some day"
        )]
        let _ = self.server.sign_out();
        self.signed_out();
    }

    fn delete_account(&mut self) {
        match self.server.delete_account() {
            Ok(()) => {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "there may be none, and the account is gone"
                )]
                let _ = fs::remove_dir_all(self.outbox.folder());
                self.photos.delete();
                self.decisions.delete();
                if let Some(session) = &self.session {
                    Answers::new(&self.home.files, session.osm_id).delete();
                    self.home.chatgpt.forget(session.osm_id);
                    Choice::default().save(&self.home.files, session.osm_id);
                }
                self.deleted = self.session.as_ref().map(|session| session.osm_id);
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "there may be none, and the account is gone"
                )]
                let _ = fs::remove_dir_all(&self.cache);
                self.signed_out();
            }
            Err(Error::SignedOut) => self.signed_out(),
            Err(error) => self.notice(format!("Nothing was deleted: {error}")),
        }
    }

    fn choose_ai(&mut self, osm_id: i64, choice: Choice) {
        self.ai = choice;
        choice.save(&self.home.files, osm_id);
        (self.tell)(News::Ai(choice));
        self.reading.insist();
        self.refresh = true;
    }

    fn connect_plan(&mut self, osm_id: i64, another: bool) {
        // Whoever connects a plan wants to use it. They can change that later.
        if self.plan.plan.is_none() && self.ai.first != Ai::ChatGpt {
            let first = Ai::ChatGpt;
            self.choose_ai(osm_id, Choice { first, ..self.ai });
        }
        match self.home.chatgpt.connect(osm_id, another) {
            Ok(page) if chatgpt::is_browsed_alone(&page) => {}
            Ok(page) => (self.tell)(News::Browse(page)),
            Err(error) => self.notice(format!("cannot start signing in: {error}")),
        }
    }

    fn disconnect_plan(&self, osm_id: i64) {
        let tell = Arc::clone(&self.tell);
        self.home.chatgpt.disconnect(osm_id, move |is_confirmed| {
            if !is_confirmed {
                tell(News::Notice(
                    "ChatGPT is disconnected from this phone, but OpenAI did not confirm it. You can \
                     also disconnect Pinhole in ChatGPT's settings."
                        .into(),
                ));
            }
        });
    }

    /// Tells what is new about the mapper's ChatGPT plan, and goes on with the photos if it can be used
    /// now, or if it is gone and ours counts again.
    fn look_after_plan(&mut self) {
        let Some(session) = &self.session else { return };
        let changes = Some(self.home.chatgpt.changes());
        if self.plan_changes == changes {
            return;
        }
        self.plan_changes = changes;
        let view = self.home.chatgpt.view(session.osm_id);
        if view == self.plan {
            return;
        }
        let state = |view: &chatgpt::View| view.plan.as_ref().map(|plan| plan.stop);
        if state(&view) != state(&self.plan) && state(&view).flatten().is_none() {
            self.reading.insist();
            self.refresh = true;
        }
        self.plan = view.clone();
        (self.tell)(News::Plan(view));
    }

    fn work(&mut self, commands: &Receiver<Command>) {
        loop {
            self.look_after_plan();
            self.look_after_new_photos();
            // The mapper sees each result right away.
            self.refresh |= self.reading.has_changed();
            self.look_ahead();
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
                Some(command) => {
                    let picked = match &command {
                        Command::Add { photos, .. } => photos.len(),
                        _ => 0,
                    };
                    self.obey(command);
                    if picked > 0 {
                        self.home.transfer.copied(picked, self.to_add());
                    }
                }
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
        let is_connecting = self.home.chatgpt.is_connecting();
        let others = if self.adding.current.is_some() || self.reading.is_busy() || is_connecting {
            Some(TICK)
        } else {
            (!self.too_old && !self.waiting.is_empty()).then(|| until(self.add_at))
        };
        // Only the map waits, so everything else goes on.
        let map = self.tiles.rests_until().filter(|_| !self.too_old);
        let map = map.map(|at| until(Some(at)));
        let ahead = if self.ahead.current.is_some() {
            Some(TICK)
        } else {
            let rests = self.ahead.rests_until(Instant::now());
            rests
                .filter(|_| self.is_idle())
                .map(|at| until(Some(at)) + TICK)
        };
        let all = work.into_iter().chain(others).chain(map).chain(ahead);
        all.min()
    }

    /// Whether nothing goes on that the mapper waits for, and more can be fetched.
    fn is_idle(&self) -> bool {
        let is_adding = self.adding.current.is_some() || !self.waiting.is_empty();
        let can_ask = self.session.is_some() && !self.too_old && self.failing.is_none();
        can_ask && self.visible && !is_adding && !self.has_work()
    }

    /// Saves what was fetched ahead, and fetches the next thing if there is nothing else to do.
    fn look_ahead(&mut self) {
        if let Some((job, result)) = self.ahead.finished() {
            self.fetched_ahead(&job, result);
        }
        let rests = self.ahead.rests_until(Instant::now()).is_some();
        if self.ahead.current.is_some() || rests || !self.is_idle() {
            return;
        }
        if self.ahead.plan.is_none() {
            self.plan_ahead();
        }
        if let Some(job) = self.ahead.next(&self.cache, &self.photos) {
            self.answers_then = self.answers;
            self.ahead.fetch(job);
        }
    }

    /// Works out what is missing, and deletes what is not needed any more.
    fn plan_ahead(&mut self) {
        let plan = ahead::plan(&self.walks, &self.known, self.shown.as_deref(), |id| {
            self.recall(&ahead::walk_name(id))
        });
        ahead::tidy(&self.cache, &plan.keep);
        self.ahead.plan = Some(plan);
        self.sweep();
        self.look_what_is_here();
    }

    /// Deletes photos that the mapper removed on another phone. The rest of the time, a photo that the server
    /// does not list can also be one that it has only just heard of, or the list can be an old one.
    fn sweep(&mut self) {
        let is_known = |walk: &Walk| self.known.get(&walk.id) == Some(walk);
        if !self.is_fresh
            || !self.walks.iter().all(is_known)
            || self.swept.as_ref() == Some(&self.walks)
        {
            return;
        }
        let new = self.waiting.iter().map(|photo| photo.sha256.clone());
        let mut known: HashSet<_> = new.collect();
        for walk in &self.walks {
            // Android can have emptied the cache in the meantime.
            let Some(detail) = self.recall::<WalkDetail>(&ahead::walk_name(&walk.id)) else {
                return;
            };
            let photos = detail.tickets.into_iter().flat_map(|ticket| ticket.photos);
            known.extend(photos.map(|photo| photo.sha256));
        }
        self.photos
            .keep_only(&known.iter().map(String::as_str).collect());
        self.swept = Some(self.walks.clone());
    }

    /// Tells which photos are on this phone, if that has changed.
    fn look_what_is_here(&mut self) {
        let mut here = self.photos.here();
        for photo in &self.waiting {
            here.sharp.insert(photo.sha256.clone());
            here.any.insert(photo.sha256.clone());
        }
        if self.here != here {
            self.here = here;
            (self.tell)(News::Here(self.here.clone()));
        }
    }

    /// Whether this phone can read a photo.
    fn can_read(&self, ticket: &Ticket) -> bool {
        let mut photos = ticket.photos.iter();
        photos.all(|photo| photo.on_server || self.here.sharp.contains(&photo.sha256))
    }

    fn fetched_ahead(&mut self, job: &Job, result: Result<Found, Error>) {
        let is_failure = result.as_ref().is_err_and(Error::is_general);
        if let Job::Large { sha256, photo_id } = job
            && !matches!(result, Ok(Found::Photo(_)))
            && self.awaited.remove(sha256)
        {
            // Now it is as urgent as if nobody had tried.
            self.enlarge.push_back((sha256.clone(), photo_id.clone()));
        }
        match (job, result) {
            (_, Err(Error::SignedOut)) => return self.signed_out(),
            (_, Err(Error::TooOld)) => return self.wait_for_update(),
            (_, Err(_)) if is_failure => {
                self.ahead.failed(job, Instant::now());
                // Finds out whether there is a connection at all, and when it is back.
                self.refresh = true;
                return;
            }
            // It is gone, which the next list of walks will say.
            (_, Err(_)) => {}
            (_, Ok(Found::GivenUp)) => return self.ahead.again(job),
            (_, Ok(Found::Walk(detail))) => {
                self.ahead.worked(job);
                if self.answers != self.answers_then {
                    return self.ahead.again(job);
                }
                self.remember_walk(&detail);
                (self.tell)(News::Fetched(*detail));
                self.ahead.plan = None;
                return;
            }
            (_, Ok(Found::Places(places))) => {
                cache::write_json(&self.cache.join(job.file()), &places)
            }
            (_, Ok(Found::Photo(bytes))) => {
                cache::write(&self.cache.join(job.file()), &bytes);
                self.look_what_is_here();
                if let Job::Large { sha256, .. } = job
                    && self.awaited.remove(sha256)
                {
                    let path = self.cache.join(job.file());
                    (self.tell)(News::Large(sha256.clone(), path, bytes));
                }
            }
        }
        self.ahead.worked(job);
    }

    /// Tells the server about the next photo, and the app how it went with the last one.
    fn look_after_new_photos(&mut self) {
        if let Some((photo, result)) = self.adding.finished() {
            self.added(&photo, result);
        }
        let is_due = self.add_at.is_none_or(|at| at <= Instant::now());
        if self.adding.current.is_none()
            && !self.too_old
            && is_due
            && let Some(photo) = self.waiting.front().cloned()
        {
            self.adding.add(photo);
        }
        self.home.transfer.waits(self.to_add());
    }

    /// How many photos the server can hear of now. Without a session, `waiting` is empty.
    fn to_add(&self) -> usize {
        if self.too_old { 0 } else { self.waiting.len() }
    }

    fn has_work(&self) -> bool {
        !self.too_old
            && (self.refresh
                || self.code.is_some()
                || !self.enlarge.is_empty()
                || !self.acts.is_empty()
                || !self.places.is_empty()
                || self.tiles.next(Instant::now()).is_some()
                || !self.wishes.is_empty()
                || !self.wanted.is_empty())
    }

    fn obey(&mut self, command: Command) {
        match command {
            Command::SignIn => self.sign_in(),
            Command::Return(link) if read_dev_link(&self.home.address, &link).is_some() => {
                self.use_dev_session(&read_dev_link(&self.home.address, &link).unwrap_or_default());
            }
            // Nobody else can make this app sign in.
            Command::Return(link) if self.proof().secret().is_some() => match read_link(&link) {
                Some(Ok(code)) => self.code = Some(code),
                Some(Err(trouble)) => {
                    self.proof().end();
                    self.sign_in_failed(trouble);
                }
                None => {}
            },
            Command::Return(_) if self.session.is_none() => {
                (self.tell)(News::SignedOut(None));
            }
            Command::Return(_) => {}
            Command::Visible(visible) if self.session.is_none() => self.visible = visible,
            Command::Act(decided) | Command::Release(decided) | Command::Hold(decided)
                if self.session.as_ref().map(|session| session.osm_id) != Some(decided.osm_id) =>
            {
                // It waits in its owner's folder, unless there is no such account any more.
                if self.deleted == Some(decided.osm_id) {
                    Decisions::new(&self.home.files, decided.osm_id).delete();
                }
                return;
            }
            _ if self.session.is_none() => return,
            Command::SignOut => return self.sign_out(),
            Command::DeleteAccount => return self.delete_account(),
            Command::ConnectPlan { another } => {
                if let Some(osm_id) = self.session.as_ref().map(|session| session.osm_id) {
                    self.connect_plan(osm_id, another);
                }
            }
            Command::ChooseAi(choice) => {
                if let Some(osm_id) = self.session.as_ref().map(|session| session.osm_id) {
                    self.choose_ai(osm_id, choice);
                }
            }
            Command::GiveUpPlan => self.home.chatgpt.give_up(),
            Command::DisconnectPlan => {
                if let Some(session) = &self.session {
                    self.disconnect_plan(session.osm_id);
                }
            }
            Command::TryPlanAgain => {
                if let Some(session) = &self.session {
                    self.home.chatgpt.try_again(session.osm_id);
                }
            }
            Command::Add { walk_id, photos } => {
                let (mut failed, mut left_out) = (0, LeftOut::default());
                let mut is_full = false;
                for photo in &photos {
                    let saved = photo.read_bytes().and_then(|bytes| {
                        match Taken::of_photo(&bytes) {
                            Taken::At(_) => self.outbox.add(&walk_id, &bytes)?,
                            taken => left_out.add(LeftOut::one(taken == Taken::Blank)),
                        }
                        Ok(())
                    });
                    if let Err(error) = saved {
                        failed += 1;
                        is_full |= matches!(
                            error.kind(),
                            ErrorKind::StorageFull | ErrorKind::QuotaExceeded
                        );
                    }
                }
                if left_out.photos > 0 {
                    (self.tell)(News::LeftOut(left_out));
                }
                if failed > 0 {
                    let of = format!("{failed} of {} photos", photos.len());
                    self.notice(if is_full {
                        format!("This phone has no space left for {of}")
                    } else {
                        format!("{of} could not be read from the phone")
                    });
                }
                self.look_in_outbox(Some(walk_id));
            }
            Command::Show(walk) => {
                if let Some(id) = &walk {
                    if let Some(detail) = self.recall::<WalkDetail>(&ahead::walk_name(id)) {
                        (self.tell)(News::Remembered(detail));
                    }
                    self.refresh = true;
                }
                self.shown = walk;
            }
            // They are not there at once.
            Command::Thumbnails { photos, .. } => {
                for (sha256, photo_id) in photos {
                    if self.here.sharp.contains(&sha256)
                        && let Some(small) = thumbnails::again(&sha256, &self.photos)
                    {
                        (self.tell)(News::Thumbnail(sha256, small));
                    } else if let Some(photo_id) = photo_id
                        && !self.wanted.iter().any(|(known, _)| *known == sha256)
                    {
                        self.wanted.push_back((sha256, photo_id));
                    }
                }
            }
            Command::Enlarge { sha256, photo_id } => {
                if let Some((path, bytes)) = self.photos.large(&sha256) {
                    (self.tell)(News::Large(sha256, path, bytes));
                } else if self.here.sharp.contains(&sha256) {
                    thumbnails::enlarge(sha256, &self.outbox, &self.photos, &self.tell);
                } else if self.ahead.is_fetching_large(&sha256) {
                    self.awaited.insert(sha256);
                } else if let Some(photo_id) = photo_id {
                    if self.awaited.is_empty() {
                        self.ahead.hurry();
                    }
                    self.enlarge.push_back((sha256, photo_id));
                }
            }
            Command::Act(decided) | Command::Release(decided) => {
                // After signing in again, it may be known from its file.
                if !self.acts.iter().any(|known| known.id == decided.id) {
                    self.acts.push_back(decided);
                }
            }
            Command::Hold(_) | Command::KnowsPublishing | Command::EndOffer => {}
            Command::TakeBack(decided) => self.acts.retain(|known| known.id != decided.id),
            Command::Places { ticket_id, at } => {
                // What is saved can be out of date, but not by much.
                if let Some(known) = self.saved_places(&ticket_id, at) {
                    (self.tell)(News::Places(ticket_id.clone(), known));
                }
                self.places.push_back((ticket_id, at));
            }
            Command::Tiles(tiles) => self.tiles.want(tiles, Instant::now()),
            Command::Edits(wishes) => {
                if wishes.contains(&Wish::Newest)
                    && let Some(edits) = self.recall("edits")
                {
                    (self.tell)(News::RememberedEdits(edits));
                }
                self.wishes = wishes.into();
            }
            Command::Retry(ticket_id) => {
                match self.server.retry(&ticket_id) {
                    Err(Error::SignedOut) => return self.signed_out(),
                    Err(error) => self.notice(error.to_string()),
                    Ok(()) => self.reading.insist(),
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
        self.add_at = None;
        self.add_pause = FIRST_PAUSE;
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
            // A photo that was added and is picked again starts over; the server will recognise it.
            self.local
                .retain(|known| !(known.status == Status::Added && same(known, photo)));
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
        self.look_what_is_here();
        self.tell_local(added_to);
        thumbnails::make(new, &self.photos, &self.tell);
    }

    fn tell_local(&self, added_to: Option<String>) {
        (self.tell)(News::Local {
            photos: self.local.clone(),
            added_to,
        });
    }

    fn step(&mut self) {
        let start = Instant::now();
        let tile = self.tiles.next(start);
        let done = if let Some(code) = self.code.clone() {
            self.finish_sign_in(&code)
        } else if let Some(decided) = self.acts.front().cloned() {
            self.act(&decided)
        } else if let Some((sha256, photo_id)) = self.enlarge.front().cloned() {
            self.fetch_large(sha256, &photo_id)
        } else if let Some((ticket_id, at)) = self.places.front().cloned() {
            self.fetch_places(ticket_id, at)
        } else if let Some(tile) = tile.filter(|tile| !tile.is_quiet) {
            self.fetch_tile(tile)
        } else if let Some(wish) = self.wishes.front().cloned() {
            self.fetch_edits(wish)
        } else if self.refresh {
            self.ask_server()
        } else if let Some(tile) = tile {
            // Nobody waits for what is only behind the words.
            self.fetch_tile(tile)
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
            Err(Error::SignedOut) => self.signed_out(),
            Err(Error::TooOld) => self.wait_for_update(),
            Err(error) => {
                self.is_failing(&error, start);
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

    /// Tells it only after a while, since most failures are over a moment later. Without a signal, a
    /// request can take long to fail, so what counts is its `start`.
    fn is_failing(&mut self, error: &Error, start: Instant) {
        let since = *self.failing.get_or_insert(start);
        if since.elapsed() >= SOON {
            self.offline = true;
            (self.tell)(News::Offline(Some(error.to_string())));
        }
    }

    fn ask_server(&mut self) -> Result<(), Error> {
        // Everything added by now is part of the answers.
        let is_added = |photo: &LocalPhoto| photo.status == Status::Added;
        let mut ids: BTreeSet<_> = self
            .local
            .iter()
            .filter(|photo| is_added(photo))
            .map(|photo| photo.walk_id.clone())
            .collect();
        ids.extend(self.shown.clone());
        let walks = self.server.walks()?;
        // The home screen shows how these get on, and how they ended.
        let is_busy = |walk: &&Walk| walk.unread_count + walk.sending_count > 0;
        let busy = walks.walks.iter().chain(&self.walks).filter(is_busy);
        let is_there = |id: &String| walks.walks.iter().any(|walk| walk.id == *id);
        ids.extend(busy.map(|walk| walk.id.clone()).filter(is_there));
        let mut details = Vec::new();
        for id in &ids {
            match self.server.walk(id) {
                Ok(detail) => details.push(detail),
                // A new walk is created with its first photo.
                Err(Error::Refused(_)) => {}
                Err(error) => return Err(error),
            }
        }
        self.refresh = false;
        self.is_fresh = true;
        self.compare(&details);
        if walks.walks.iter().any(|walk| walk.unread_count > 0) {
            self.reading.look_if_idle();
        }
        let any = |has: fn(&Walk) -> bool| walks.walks.iter().any(has);
        // Photos that wait for more budget are in no hurry. The last ones that it was enough for are.
        let moves = |ticket: &Ticket| {
            ticket.state == TicketState::Working && ticket.reading != ReadingState::Waiting
        };
        let is_unread = |ticket: &Ticket| ticket.state == TicketState::Working && !ticket.stuck;
        let tickets = || details.iter().flat_map(|detail| &detail.tickets);
        // Those that only another phone can read are in no hurry either.
        let reads_here = tickets().any(|ticket| {
            is_unread(ticket) && (ticket.reading == ReadingState::Done || self.can_read(ticket))
        });
        let plan = self.plan.plan.as_ref();
        let rests = match self.ai.used(plan.is_some()) {
            None => true,
            Some(Ai::ChatGpt) => plan.is_some_and(|plan| plan.stop.is_some()),
            Some(Ai::Pinhole) => {
                walks.account.as_ref().is_some_and(is_used_up) && !tickets().any(moves)
            }
        };
        let pause = if any(|walk| walk.sending_count > 0) || !rests && reads_here {
            Some(WHILE_BUSY)
        } else {
            any(|walk| walk.ready_count + walk.unread_count > 0).then_some(WHILE_STUCK)
        };
        self.ask_again = pause
            .filter(|_| self.visible)
            .map(|pause| Instant::now() + pause);
        self.local.retain(|photo| !is_added(photo));
        self.remember("walks", &walks);
        for detail in &details {
            self.remember_walk(detail);
        }
        self.walks.clone_from(&walks.walks);
        self.ahead.plan = None;
        self.show(walks.account, walks.walks, details);
        Ok(())
    }

    fn show(&self, account: Option<Account>, walks: Vec<Walk>, details: Vec<WalkDetail>) {
        (self.tell)(News::Server {
            account,
            walks,
            details,
            local: self.local.clone(),
        });
    }

    /// Lets originals go of which the server knows what they show, also if another phone has read them, or
    /// if this one was stopped right after it.
    fn compare(&self, details: &[WalkDetail]) {
        let to_read: HashSet<_> = self.photos.to_read().into_iter().collect();
        for ticket in details.iter().flat_map(|detail| &detail.tickets) {
            for photo in &ticket.photos {
                let is_waiting = ticket.reading == ReadingState::Waiting && !photo.on_server;
                match to_read.contains(&photo.sha256) {
                    true if ticket.reading == ReadingState::Done => {
                        self.photos.was_read(&photo.sha256);
                    }
                    false if is_waiting => self.photos.read_again(&photo.sha256),
                    _ => {}
                }
            }
        }
    }

    fn fetch_thumbnail(&mut self, sha256: &str, photo_id: &str) -> Result<(), Error> {
        let bytes = match self.server.thumbnail(photo_id) {
            Err(error) if error.is_general() => return Err(error),
            // Without an answer, the photo is gone. The next answer will say so.
            bytes => bytes.unwrap_or_default(),
        };
        self.wanted.pop_front();
        if !bytes.is_empty() {
            cache::write(&self.cache.join(ahead::thumbnail_file(sha256)), &bytes);
            self.look_what_is_here();
            (self.tell)(News::Thumbnail(sha256.to_owned(), bytes));
        }
        Ok(())
    }

    fn fetch_large(&mut self, sha256: String, photo_id: &str) -> Result<(), Error> {
        let bytes = match self.server.large(photo_id) {
            Err(error) if error.is_general() => return Err(error),
            // Without an answer, the thumbnail stays on the screen instead.
            bytes => bytes.unwrap_or_default(),
        };
        self.enlarge.pop_front();
        if !bytes.is_empty() {
            let path = self.cache.join(ahead::large_file(&sha256));
            cache::write(&path, &bytes);
            self.look_what_is_here();
            (self.tell)(News::Large(sha256, path, bytes));
        }
        Ok(())
    }

    /// Sends the first decision.
    fn act(&mut self, decided: &Decided) -> Result<(), Error> {
        self.answers += 1;
        let builds_on = |id: &String| self.refused.contains(id);
        if decided.after.as_ref().is_some_and(builds_on) {
            // The mapper has heard of it already.
            self.refuse(&decided.ticket_id);
            return Ok(());
        }
        // Several quick decisions were all made at the first one's revision.
        let own = self.revisions.get(&decided.ticket_id);
        let revision = own.map_or(decided.revision, |own| decided.revision.max(*own));
        match self.server.act(decided, revision) {
            Err(error) if error.is_general() => return Err(error),
            Ok(answer) => self.confirm(decided, answer),
            Err(error) => {
                self.notice(format!("Not saved: {error}"));
                self.refuse(&decided.ticket_id);
            }
        }
        // The numbers on the other screens changed too.
        self.refresh |= self.acts.is_empty();
        Ok(())
    }

    /// The server carried out the first decision.
    fn confirm(&mut self, decided: &Decided, answer: Option<(Ticket, i64)>) {
        let ticket_id = &decided.ticket_id;
        if answer.is_none() {
            self.forget_photos(decided);
        }
        let ticket = answer.map(|(ticket, revision)| {
            self.revisions.insert(ticket_id.clone(), revision);
            ticket
        });
        // From here on, the phone remembers the result instead of the decision.
        self.remember_ticket(decided, ticket.as_ref());
        // The file goes last.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "if the file stays, the decision is sent again, which does nothing"
        )]
        let _ = self
            .decisions
            .save_revisions(&self.revisions)
            .and_then(|()| self.decisions.remove(decided));
        self.acts.pop_front();
        (self.tell)(match ticket {
            Some(ticket) => News::Saved(Box::new(ticket)),
            None => News::Removed(ticket_id.clone()),
        });
    }

    /// Deletes the pictures of a ticket that was removed.
    fn forget_photos(&mut self, decided: &Decided) {
        let detail = self.recall::<WalkDetail>(&ahead::walk_name(&decided.walk_id));
        let tickets = detail.into_iter().flat_map(|detail| detail.tickets);
        for ticket in tickets.filter(|ticket| ticket.id == decided.ticket_id) {
            for photo in &ticket.photos {
                self.photos.remove(&photo.sha256);
            }
        }
        self.look_what_is_here();
    }

    /// The server refused the first decision, which is about this ticket. The later ones about it
    /// were made in the belief that this one counts. "Publish" would send something else without it.
    fn refuse(&mut self, ticket_id: &str) {
        if let Err(error) = self.decisions.remove_all(ticket_id) {
            self.notice(format!("cannot forget what was not saved: {error}"));
        }
        let all = std::mem::take(&mut self.acts);
        let (gone, left): (VecDeque<_>, _) = all
            .into_iter()
            .partition(|decided| decided.ticket_id == ticket_id);
        self.acts = left;
        for decided in gone {
            self.refused.insert(decided.id);
            (self.tell)(News::NotSaved(decided.ticket_id));
        }
        self.refresh = true;
    }

    /// Updates what is shown after the next start until the server answers.
    fn remember_ticket(&self, decided: &Decided, ticket: Option<&Ticket>) {
        let name = ahead::walk_name(&decided.walk_id);
        let Some(mut detail) = self.recall::<WalkDetail>(&name) else {
            return;
        };
        let all = &mut detail.tickets;
        match ticket {
            Some(ticket) => {
                for known in all.iter_mut().filter(|known| known.id == ticket.id) {
                    known.clone_from(ticket);
                }
            }
            None => all.retain(|known| known.id != decided.ticket_id),
        }
        self.remember(&name, &detail);
    }

    /// Without knowing where the photo was taken, there is nothing around it.
    fn saved_places(&self, ticket_id: &str, at: Option<Location>) -> Option<Places> {
        let file = ahead::places_file(ticket_id, at?);
        self.recall(file.trim_end_matches(".json"))
    }

    fn fetch_places(&mut self, ticket_id: String, at: Option<Location>) -> Result<(), Error> {
        let known = self.saved_places(&ticket_id, at);
        let found = match self.server.places(&ticket_id) {
            Err(error) if error.is_general() => return Err(error),
            Err(_) => known.clone().unwrap_or_default(),
            Ok(found) => found,
        };
        self.places.pop_front();
        if known.as_ref() != Some(&found) {
            if let Some(at) = at {
                let file = ahead::places_file(&ticket_id, at);
                cache::write_json(&self.cache.join(file), &found);
            }
            (self.tell)(News::Places(ticket_id, found));
        }
        Ok(())
    }

    fn fetch_tile(&mut self, tile: Piece) -> Result<(), Error> {
        let bytes = match self.server.tile(tile.id) {
            Err(error) if error.is_general() => return Err(error),
            Err(Error::NoMap(_)) => {
                self.tiles.rest(Instant::now());
                return Ok(());
            }
            bytes => bytes.unwrap_or_default(),
        };
        self.tiles.done(tile, Instant::now());
        if tile.is_quiet {
            if let Some(quiet) = Quiet::new(&bytes) {
                (self.tell)(News::QuietTile(tile.id, quiet));
            }
        } else if !bytes.is_empty() {
            (self.tell)(News::Tile(tile.id, bytes));
        }
        Ok(())
    }

    fn fetch_edits(&mut self, wish: Wish) -> Result<(), Error> {
        let answer = match &wish {
            Wish::Newest => Answer::Edits(told(self.server.edits(None))?),
            Wish::Before(time) => Answer::Edits(told(self.server.edits(Some(time)))?),
            Wish::Detail(id) => Answer::Detail(told(self.server.edit(*id).map(Box::new))?),
        };
        self.wishes.pop_front();
        if let (Wish::Newest, Answer::Edits(Ok(edits))) = (&wish, &answer) {
            self.remember("edits", edits);
        }
        (self.tell)(News::Edits(wish, answer));
        Ok(())
    }

    fn added(&mut self, photo: &Waiting, result: Result<AddedPhoto, Error>) {
        let result = result.and_then(|added| {
            // Now it is only here, and can be read.
            let taken = self.photos.take(&photo.sha256, &photo.path);
            taken.map_err(|error| Error::Unavailable(error.to_string()))?;
            Ok(added)
        });
        match result {
            Ok(added) => {
                self.is_reachable();
                self.home.transfer.worked();
                self.duplicates += usize::from(added.duplicate);
                for known in &mut self.local {
                    if known.walk_id == photo.walk_id && known.sha256 == photo.sha256 {
                        known.status = Status::Added;
                        // A photo that was there before keeps its walk.
                        known.walk_id.clone_from(&added.walk_id);
                    }
                }
                self.is_fresh = false;
                self.home.transfer.added(self.to_add().saturating_sub(1));
                self.reading.look();
            }
            Err(error @ (Error::BadPhoto(_) | Error::NoLocation(_))) => {
                if let Error::NoLocation(is_blank) = error {
                    (self.tell)(News::LeftOut(LeftOut::one(is_blank)));
                } else {
                    self.notice(format!("A photo was not accepted: {error}"));
                }
                self.local.retain(|known| known.sha256 != photo.sha256);
                self.photos.remove(&photo.sha256);
            }
            Err(Error::SignedOut) => return self.signed_out(),
            Err(Error::TooOld) => return self.wait_for_update(),
            Err(error) => {
                self.is_failing(&error, Instant::now());
                self.home.transfer.failed();
                self.add_at = Some(Instant::now() + self.add_pause);
                self.add_pause = (self.add_pause * 2).min(LONGEST_PAUSE);
                return;
            }
        }
        self.add_at = None;
        self.add_pause = FIRST_PAUSE;
        if let Err(error) = self.outbox.remove(photo) {
            self.notice(format!("cannot remove a photo: {error}"));
        }
        self.waiting.retain(|known| known != photo);
        self.tell_local(None);
        // Its result comes soon, and nobody should have to wait for the other photos.
        self.refresh = true;
        if self.waiting.is_empty() && self.duplicates > 0 {
            let photos = crate::labels::count(self.duplicates, "photo");
            self.notice(format!("Skipped {photos} added before"));
            self.duplicates = 0;
        }
    }

    fn remember_walk(&mut self, detail: &WalkDetail) {
        let id = &detail.walk.id;
        self.remember(&ahead::walk_name(id), detail);
        self.known.insert(id.clone(), detail.walk.clone());
    }

    fn recall<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let bytes = fs::read(self.cache.join(format!("{name}.json"))).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn remember<T: Serialize>(&self, name: &str, value: &T) {
        cache::write_json(&self.cache.join(format!("{name}.json")), value);
    }
}
