//! Keeps everything that is on this phone, on one background thread: new photos, what is known about them, and
//! what the mapper decides. Whatever takes long or needs a connection has threads of its own, and tells this one
//! when there is something new.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use pinhole_core::data::{
    Cover, Edits, ObjectId, Outcome, Places, Taken, Ticket, TicketState, Turn, Walk, WalkDetail,
};
use pinhole_core::{
    osm::login::{Mapper, Tokens},
    places::{Element, overpass::Dated},
    record::{self, EXAMPLE, Reader, Record, Sending, SentBy, WITHOUT_PHOTO},
    words::{self, explain},
};
use pinhole_design::Age;
use pinhole_protocol::{Activated, Device};
use rune::{FileHandle, credentials::Credentials};

use crate::{
    adding::{self, Adding},
    ai::{Ai, Choice},
    allowance::{Allowance, Verdict},
    atlas::{Atlas, Painter},
    background::Transfer,
    cache,
    card_map::Quiet,
    chatgpt::{self, ChatGpt},
    connection::{Connection, SOON, Service},
    decisions::{Act, Decided, Decisions},
    device,
    edits::{Answer, Wish},
    example, library,
    local::{self, Local, now_ms},
    location::{self, Fix},
    map::{Piece, TileId},
    osm::{Site, browse_alone, done},
    outbox::{Outbox, Waiting, new_id},
    owner::{GUEST, Owner},
    permits::Permits,
    photos::{Here, Photos},
    publisher::{self, Publisher},
    reading::Reading,
    scout::{Scout, Why},
    server::{Error, Server},
    session::{self, Attempt, Trouble, read_dev_link, read_link},
    stale::Block,
    thumbnails,
    update::Updates,
};

pub enum Command {
    /// Photos the mapper picked for a new or existing walk.
    Add {
        walk_id: String,
        photos: Vec<FileHandle>,
    },
    /// The example that is a part of the app.
    AddExample,
    /// Get small photos, by their hashes.
    Thumbnails(Vec<String>),
    /// Get a large copy of a photo, by its hash.
    Enlarge(String),
    /// Something the mapper decided. It is saved before anything else happens with it.
    Act(Decided),
    /// The same, but it does not count yet, because the mapper can still take it back. If the app is
    /// closed before that, it counts after the next start.
    Hold(Decided),
    /// The time to take it back is over.
    Release(Decided),
    /// The mapper took it back, so it must never count.
    TakeBack(Decided),
    /// The mapper confirmed what publishing means, so this phone does not ask again.
    KnowsPublishing,
    /// The mapper answered the offer to show the progress in a notification, or left it alone, so this
    /// phone does not make it again.
    EndOffer,
    /// How old a place has to be for the map of places to update. The phone remembers it.
    ShowFrom(Age),
    /// The mapper answered the offer of a newer version of the app, so it is not made again for a while.
    EndUpdate,
    /// List all places around a ticket's photo.
    Places(String),
    /// Fetch pieces of the map.
    Tiles(Vec<Piece>),
    /// All that the pages about the mapper's edits want now, most urgent first.
    Edits(Vec<Wish>),
    /// Look for old places on this part of the map, or not any more.
    Survey(Option<Block>),
    /// Open a draft for this place, keeping any edits already made.
    EditPlace(Element),
    /// Say where the mapper is from now on, or not any more.
    Locate(bool),
    /// Read a photo again after a failure, or one that the mapper began to check by hand.
    Read(String),
    /// Whether the app is on the screen.
    Visible(bool),
    /// Connect OpenStreetMap to publish, and then come back to this ticket if there is one.
    SignIn(Option<String>),
    /// The browser opened the app with this address.
    Return(String),
    /// Do not publish for the mapper any more.
    SignOut,
    /// Turn Pinhole AI on for this phone.
    Activate,
    /// Turn it off, and delete the answers that our server still has.
    Deactivate,
    /// Delete all photos and places from this phone.
    DeleteAll,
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
    /// Android says that there may be a connection again.
    SendAgain,
    /// Another thread has something new.
    Nudge,
    /// The app is closing.
    End,
}

/// Tells the worker that there is something new.
pub type Nudge = Arc<dyn Fn() + Send + Sync>;

/// A picked photo that has no ticket yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPhoto {
    pub walk_id: String,
    pub sha256: String,
    pub captured_local: Option<String>,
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
    /// Everything on this phone, at one moment.
    Everything {
        walks: Vec<WalkDetail>,
        /// Those without a ticket.
        local: Vec<LocalPhoto>,
        /// The walk whose picked photos are now all in the list.
        added_to: Option<String>,
    },
    /// How much of Pinhole AI is left for this phone.
    Device(Device),
    /// Whether it is being turned on right now.
    Activating(bool),
    /// It was not turned on.
    NotActivated(device::Trouble),
    /// These are not added, and not kept either.
    LeftOut(LeftOut),
    /// By the photo's hash.
    Thumbnail(String, Vec<u8>),
    /// By the photo's hash, too, with the file that has it.
    Large(String, PathBuf, Vec<u8>),
    /// The places that are to be taken off the map and are still on it. They have no photo.
    Removals(Vec<Ticket>),
    /// This place stays on the map, for this reason.
    NotRemoved(Element, &'static str),
    /// Which photos this phone has.
    Here(Here),
    /// What the mapper decided before the app was closed and is not carried out yet.
    Unsent(Vec<Decided>),
    /// The decision with this ID is not saved any more.
    TakenBack(String),
    /// A ticket after a decision of the mapper was carried out.
    Saved(Box<Ticket>),
    /// A ticket is gone, as the mapper wanted.
    Removed(String),
    /// A decision about this ticket was not possible. This is its real state, if there is one.
    NotSaved(String, Option<Box<Ticket>>),
    /// All places and houses around a ticket's photo.
    Places(String, Places),
    Tile(TileId, Vec<u8>),
    QuietTile(TileId, Quiet),
    /// The newest edits as they were the last time.
    RememberedEdits(Edits),
    Edits(Wish, Answer),
    /// The mapper has just changed these on OpenStreetMap.
    Published(Vec<ObjectId>),
    /// The businesses on this part of the map, or why they are not there yet.
    Surveyed(Block, Result<Vec<Dated>, Why>),
    /// Where the mapper is, or why nobody knows.
    Located(Fix),
    /// Why a service cannot be reached, or None once all can.
    Offline(Option<String>),
    /// Something the mapper should know.
    Notice(String),
    /// The page on which signing in goes on.
    Browse(String),
    /// What there is to say about the mapper's ChatGPT plan.
    Plan(chatgpt::View),
    /// Which AIs they use.
    Ai(Choice),
    /// Why the AI in use has not worked for longer than a moment. None if it works.
    Failing(Option<String>),
    /// Someone on this phone has confirmed what publishing means.
    KnowsPublishing,
    /// How old a place has to be for the map of places to update, as it was the last time.
    ShowFrom(Age),
    /// This phone has not offered yet to show the progress in a notification.
    MayOffer,
    /// There is a newer version of the app. Whether to offer it now, and not only in the settings.
    Newer {
        version: String,
        is_offered: bool,
    },
    /// The server only works with newer versions of the app, or a newer one was here before.
    TooOld,
    /// What this phone is connected to.
    Accounts {
        /// Who publishes, or did until OpenStreetMap ended that.
        owner: Owner,
        /// Whether this phone can edit in their name.
        is_signed_in: bool,
        /// Whether Pinhole AI is on.
        has_pinhole: bool,
    },
    /// All photos and places are deleted.
    Deleted,
    /// Signing in did not work, or not for everything.
    NotSignedIn(Trouble),
    /// The ticket from which the mapper signed in.
    GoOn(String),
    /// The requested draft is ready. The mapper may have left its pin in the meantime.
    Editing(String),
}

pub type Tell = Arc<dyn Fn(News) + Send + Sync>;

/// What stays the same whoever uses the app.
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
    /// Where the mapper edits.
    pub osm: Site,
    pub permits: Arc<Permits>,
    pub atlas: Arc<Atlas>,
    pub connection: Arc<Connection>,
}

pub struct Worker {
    home: Home,
    nudge: Nudge,
    painter: Painter,
    scout: Scout,
    /// Who is connected to OpenStreetMap, or was until that ended by itself.
    owner: Owner,
    /// With this, the phone uses Pinhole AI.
    active: Option<Activated>,
    /// What came of turning it on, from another thread. None if that is not going on.
    activation: Option<Arc<OnceLock<Result<Activated, device::Trouble>>>>,
    /// The names of all who have been the owner.
    names: HashMap<i64, String>,
    /// Whether this phone can edit in the mapper's name.
    is_signed_in: bool,
    /// Whether only an update of the app helps. Nothing happens until then.
    too_old: bool,
    /// The code from the browser, until it is clear whose it is.
    code: Option<String>,
    /// What OpenStreetMap gave for it. A code works only once.
    tokens: Option<Tokens>,
    code_at: Option<Instant>,
    local: Arc<Local>,
    outbox: Outbox,
    photos: Photos,
    waiting: VecDeque<Waiting>,
    adding: Adding,
    add_pause: Duration,
    add_at: Option<Instant>,
    duplicates: usize,
    /// The walks of photos that were just copied.
    added_to: Vec<String>,
    /// Hashes of picked photos whose thumbnails were made.
    asked: HashSet<String>,
    reading: Reading,
    allowance: Allowance,
    publisher: Publisher,
    /// "Publish" that the mapper can still take back.
    held: HashSet<String>,
    decisions: Decisions,
    /// Decisions to carry out, in this order. All of them are saved.
    acts: VecDeque<Decided>,
    act_at: Option<Instant>,
    /// The IDs of decisions that were not possible, and of those that built on them.
    refused: HashSet<String>,
    /// The tickets around which the mapper has looked.
    around: HashSet<String>,
    /// As the app knows them. None if it does not.
    removals: Option<Vec<Ticket>>,
    /// As the app knows it.
    here: Here,
    /// Whether the app does not know everything yet.
    is_new: bool,
    offline: bool,
    /// The mapper's ChatGPT plan as the app shows it, and what [`ChatGpt::changes`] said then.
    plan: chatgpt::View,
    /// Why the AI in use does not work, as the app knows it.
    failing: Option<String>,
    plan_changes: Option<u64>,
    ai: Choice,
}

/// An empty file that is there once someone has confirmed what publishing means. It is about the
/// phone and not about photos, so it is not in the library.
fn knows_publishing(files: &Path) -> PathBuf {
    files.join("knows-publishing")
}

/// The same for the offer to show the progress in a notification, once that is over.
fn was_offered(files: &Path) -> PathBuf {
    files.join("was-offered-progress")
}

/// How old a place has to be for the map of places to update.
fn oldness(files: &Path) -> PathBuf {
    files.join("oldness")
}

/// What is in that file.
const OLDNESS: [(Age, &[u8]); 3] = [
    (Age::Months, b"months"),
    (Age::Years, b"years"),
    (Age::Long, b"long"),
];

/// None if the mapper has never chosen, or the file is broken.
fn saved_oldness(files: &Path) -> Option<Age> {
    let saved = fs::read(oldness(files)).ok()?;
    let mut all = OLDNESS.into_iter();
    Some(all.find(|(_, word)| *word == saved)?.0)
}

fn save_oldness(files: &Path, age: Age) {
    if let Some((_, word)) = OLDNESS.iter().find(|(known, _)| *known == age) {
        cache::write(&oldness(files), word);
    }
}

/// Saves decisions at once, and passes all commands on in the same order. Nothing here waits for anything else.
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
    let all = Photos::new(&library::folder(files), &library::folder(cache));
    let decisions = Decisions::new(files);
    let mut updates = Updates::start(files, tell);
    for mut command in commands {
        let mut taken_back = None;
        match &mut command {
            Command::Thumbnails(photos) => {
                photos.retain(|sha256| {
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
                let saved = decisions.save(decided);
                if let Err(error) = saved {
                    let text = format!("Keep the app open, this phone cannot save: {error}");
                    tell(News::Notice(text));
                }
            }
            Command::TakeBack(decided) => {
                let removed = decisions.remove(decided);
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
            Command::ShowFrom(age) => save_oldness(files, *age),
            // Also if the worker does nothing any more, because the app is too old.
            Command::EndUpdate => updates.answered(),
            Command::Visible(is_visible) => updates.visible(*is_visible),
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

const DAMAGED: &str = "What was saved about your photos is damaged, so the app started a new list. Your photos are \
                       still on this phone.";
/// How often to try to move everything to the library before the app goes on without the rest.
const MOVES: usize = 5;

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// How often to look whether the browser is back from OpenAI.
const TICK: Duration = Duration::from_millis(150);

/// Opens the library. Without it, there is nothing that the app could do, so this waits until it works. None
/// if a newer version of the app has used it.
fn open(home: &Home) -> Option<Arc<Local>> {
    let folder = library::folder(&home.files);
    let mut is_first = true;
    loop {
        match Local::open(&folder) {
            Ok(local) => {
                crate::diagnostics::record(crate::diagnostics::Event::Database {
                    damaged: local.was_damaged,
                });
                if local.was_damaged {
                    (home.tell)(News::Notice(DAMAGED.into()));
                }
                return Some(Arc::new(local));
            }
            Err(local::Error::TooNew) => return None,
            Err(error) => {
                crate::diagnostics::record(crate::diagnostics::Event::DatabaseError);
                if std::mem::take(&mut is_first) {
                    (home.tell)(News::Notice(error.to_string()));
                }
                thread::sleep(FIRST_PAUSE * 2);
            }
        }
    }
}

/// Moves what older apps had for each mapper to the library. False if only a newer app can do that.
///
/// If it does not work, for example because the phone is full, the rest stays where it is until the next start.
fn gather(home: &Home, last: i64) -> bool {
    let old = library::old_owners(&home.files, &home.cache, last);
    let mut ids = old.unwrap_or_default();
    if !ids.contains(&last) {
        ids.insert(0, last);
    }
    if !home.chatgpt.adopt(&ids) {
        (home.tell)(News::Notice(
            "This phone could not save your ChatGPT sign-in. You may have to connect it again"
                .into(),
        ));
    }
    for n in 1..=MOVES {
        match library::gather(&home.files, &home.cache, last) {
            Ok(was_damaged) => {
                if was_damaged {
                    (home.tell)(News::Notice(DAMAGED.into()));
                }
                return true;
            }
            Err(local::Error::TooNew) => return false,
            Err(error) if n == MOVES => (home.tell)(News::Notice(format!(
                "Some of your photos are not here yet, but still on this phone. Make some space and start the \
                 app again: {error}"
            ))),
            Err(_) => thread::sleep(FIRST_PAUSE),
        }
    }
    true
}

impl Worker {
    /// None if only an update of the app helps.
    fn new(
        home: Home,
        nudge: Nudge,
        painter: Painter,
        owner: Owner,
        active: Option<Activated>,
    ) -> Option<Self> {
        let library = library::folder(&home.files);
        let local = open(&home)?;
        let photos = Photos::new(&library, &library::folder(&home.cache));
        let who = active.as_ref();
        let permit = home.permits.of(owner.osm_id);
        let is_signed_in = permit.is_some();
        Some(Self {
            adding: Adding::start(&local, &photos, &nudge),
            reading: Reading::start(&home, who, &local, &photos, &nudge),
            allowance: Allowance::start(&home, who, &nudge),
            scout: Scout::start(Arc::clone(&home.atlas), Arc::clone(&home.tell)),
            publisher: Publisher::start(&home, owner.osm_id, permit, &local, &photos, &nudge),
            held: HashSet::new(),
            outbox: Outbox::new(library.join("outbox")),
            decisions: Decisions::new(&home.files),
            ai: Choice::load(&home.files),
            names: library::names(&home.files),
            local,
            photos,
            nudge,
            painter,
            owner,
            active,
            activation: None,
            is_signed_in,
            too_old: false,
            code: None,
            tokens: None,
            code_at: None,
            waiting: VecDeque::new(),
            add_pause: FIRST_PAUSE,
            add_at: None,
            duplicates: 0,
            added_to: Vec::new(),
            asked: HashSet::new(),
            acts: VecDeque::new(),
            act_at: None,
            refused: HashSet::new(),
            around: HashSet::new(),
            removals: None,
            here: Here::default(),
            is_new: true,
            offline: false,
            plan: chatgpt::View::default(),
            failing: None,
            plan_changes: None,
            home,
        })
    }

    /// Runs until the app drops its end of the channel. All commands go through this thread, which
    /// saves decisions at once, and then on to another one, which can take longer for each of them.
    pub fn run(home: Home, commands: &Receiver<Command>) {
        let (saved, next) = channel();
        let (files, tell) = (home.files.clone(), Arc::clone(&home.tell));
        let cache = home.cache.clone();
        let transfer = Arc::clone(&home.transfer);
        if knows_publishing(&files).exists() {
            tell(News::KnowsPublishing);
        }
        if let Some(age) = saved_oldness(&files) {
            tell(News::ShowFrom(age));
        }
        if !was_offered(&files).exists() {
            tell(News::MayOffer);
        }
        let nudges = saved.clone();
        let nudge: Nudge = Arc::new(move || {
            #[expect(clippy::let_underscore_must_use, reason = "the app is closing")]
            let _ = nudges.send(Command::Nudge);
        });
        let again = saved.clone();
        transfer.on_send_again(move || {
            #[expect(clippy::let_underscore_must_use, reason = "the app is closing")]
            let _ = again.send(Command::SendAgain);
        });
        let worker = thread::spawn(move || Self::start(home, nudge, &next));
        keep(&files, &cache, commands, &saved, &tell, &transfer);
        #[expect(clippy::let_underscore_must_use, reason = "it has ended already")]
        let _ = saved.send(Command::End);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "fails only if it panicked, which Rust has reported already"
        )]
        let _ = worker.join();
        transfer.end();
    }

    fn start(home: Home, nudge: Nudge, commands: &Receiver<Command>) {
        let active = session::load(&home.credentials).unwrap_or_else(|error| {
            (home.tell)(News::Notice(format!(
                "cannot read whether Pinhole AI is on: {error}"
            )));
            None
        });
        // With an older app, Pinhole AI needed an account.
        let before = session::old::owner(&home.credentials);
        let mut owner = Owner::load(&home.files);
        // From before owners were written down. Later, a session says nothing about who publishes.
        let from_session = before
            .clone()
            .filter(|_| !Owner::is_known(&home.files))
            .filter(|_| !library::folder(&home.files).exists());
        if let Some(someone) = session::developer().or(from_session) {
            owner = someone;
        }
        owner.save(&home.files);
        let is_new_enough = gather(&home, owner.osm_id);
        library::remember(&home.files, &owner);
        if let Some(before) = &before {
            library::remember(&home.files, before);
        }
        session::old::forget(&home.credentials);
        let tell = Arc::clone(&home.tell);
        if let Err(error) = library::finish_deleting(&home.files, &home.cache) {
            library::give_up_deleting(&home.files);
            tell(News::Notice(format!("Not everything is deleted: {error}")));
        }
        home.permits.end_all();
        let painter = Painter::start(Arc::clone(&home.atlas), &home.cache, Arc::clone(&home.tell));
        let worker = is_new_enough
            .then(|| Self::new(home, nudge, painter, owner, active))
            .flatten();
        let Some(mut worker) = worker else {
            tell(News::TooOld);
            // Decisions are still saved by the other thread.
            return while !matches!(commands.recv(), Ok(Command::End) | Err(_)) {};
        };
        worker.enter();
        (worker.home.tell)(News::Unsent(worker.acts.clone().into()));
        worker.show();
        worker.work(commands);
    }

    /// Tells what this phone is connected to, and everything that is on it.
    fn enter(&mut self) {
        (self.home.tell)(News::Accounts {
            owner: self.owner.clone(),
            is_signed_in: self.is_signed_in,
            has_pinhole: self.active.is_some(),
        });
        (self.home.tell)(News::Ai(self.ai));
        if let Err(error) = self
            .local
            .refresh(now_ms())
            .and_then(|()| self.local.tidy())
        {
            self.notice(error.to_string());
        }
        self.photos.take_old();
        self.look_for_decisions();
        self.look_in_outbox(None);
        self.look_what_is_here();
    }

    /// Finds what is not carried out yet. What the mapper can still take back is not among it.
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
        let mut waiting: VecDeque<_> = waiting.into();
        waiting.retain(|decided| !self.held.contains(&decided.id));
        self.acts = waiting;
    }

    /// Goes on with other connections. All photos and places stay as they are.
    fn go_on_as(&mut self, owner: Owner, active: Option<Activated>) {
        self.home.transfer.reads(0);
        self.home.transfer.sends(0);
        self.home.connection.forget();
        // From here on, no other thread can change anything there. An upload that is about to begin does not.
        self.local.close();
        owner.save(&self.home.files);
        library::remember(&self.home.files, &owner);
        let new = Self::new(
            self.home.clone(),
            Arc::clone(&self.nudge),
            Painter::start(
                Arc::clone(&self.home.atlas),
                &self.home.cache,
                Arc::clone(&self.home.tell),
            ),
            owner,
            active,
        );
        let held = std::mem::take(&mut self.held);
        let activation = self.activation.take();
        match new {
            Some(new) => *self = new,
            None => return self.wait_for_update(),
        }
        self.held = held;
        self.activation = activation;
        self.enter();
        self.show();
    }

    /// Everything that is left to do waits for a newer app. Photos are safe.
    fn wait_for_update(&mut self) {
        self.too_old = true;
        self.home.transfer.end();
        (self.home.tell)(News::TooOld);
    }

    /// Pinhole AI is off now. Everything is still here, and so is the permission to publish.
    fn left_pinhole(&mut self) {
        session::forget(&self.home.credentials);
        self.go_on_as(self.owner.clone(), None);
    }

    /// OpenStreetMap does not accept the mapper's token any more. Everything is still here.
    fn refused(&mut self) {
        let osm_id = self.owner.osm_id;
        if let Some(token) = self.home.permits.of(osm_id) {
            self.home.permits.is_over(osm_id, &token);
        }
        self.go_on_as(self.owner.clone(), self.active.clone());
    }

    fn sign_in(&mut self, ticket_id: Option<String>) {
        crate::diagnostics::record(crate::diagnostics::Event::SignInStarted);
        match Attempt::start(&self.home.files, ticket_id) {
            Ok(attempt) => {
                self.home.permits.settle();
                let page = attempt.page(&self.home.osm.login());
                match browse_alone(&page) {
                    Some(link) => self.returned(&link),
                    None => (self.home.tell)(News::Browse(page)),
                }
            }
            Err(error) => self.notice(format!("cannot start signing in: {error}")),
        }
    }

    /// The browser opened the app.
    fn returned(&mut self, link: &str) {
        if let Some(session) = read_dev_link(&self.home.address, link) {
            return self.use_dev_session(&session);
        }
        let attempt = Attempt::load(&self.home.files);
        let back = read_link(link);
        match (attempt, back) {
            (Some(attempt), Some(back)) if attempt.state == back.state => match back.code {
                Ok(code) => {
                    self.code = Some(code);
                    self.tokens = None;
                    self.code_at = None;
                }
                Err(trouble) => {
                    Attempt::end(&self.home.files);
                    self.not_signed_in(trouble);
                }
            },
            // Nobody else can make this app sign in, or end a sign-in.
            _ => self.not_signed_in(Trouble::Expired),
        }
    }

    /// For development only, see [`read_dev_link`].
    fn use_dev_session(&mut self, token: &str) {
        if Server::new(&self.home.address, Some(token))
            .device()
            .is_err()
        {
            return self.not_signed_in(Trouble::Failed("the token is not valid".into()));
        }
        self.activated(Activated {
            token: token.to_owned(),
        });
        let mapper = Mapper {
            id: 1,
            name: "Developer".into(),
        };
        // The stand-in takes any token.
        self.connect(mapper, "fake", None);
    }

    fn not_signed_in(&self, trouble: Trouble) {
        crate::diagnostics::record(crate::diagnostics::Event::SignInFinished { ok: false });
        (self.home.tell)(News::NotSignedIn(trouble));
    }

    /// Exchanges the code from the browser for a permission to edit, and finds out whose it is.
    fn finish_sign_in(&mut self, code: &str) {
        let Some(attempt) = Attempt::load(&self.home.files) else {
            self.code = None;
            return self.not_signed_in(Trouble::Expired);
        };
        let start = Instant::now();
        let login = self.home.osm.login();
        let tokens = match &self.tokens {
            Some(tokens) => Ok(tokens.clone()),
            None => done(login.tokens(code, &attempt.verifier)),
        };
        let found = tokens.and_then(|tokens| {
            self.tokens = Some(tokens.clone());
            let mapper = done(login.owner(&tokens.access))?;
            Ok((tokens, mapper))
        });
        let (tokens, mapper) = match found {
            // The code is still valid for some minutes.
            Err(error) if error.status.is_none_or(|status| status >= 500) => {
                self.code_at = Some(Instant::now() + FIRST_PAUSE);
                let connection = &self.home.connection;
                return connection.fails(Service::OpenStreetMap, start, &error.detail);
            }
            found => {
                self.code = None;
                self.tokens = None;
                match found {
                    Ok(found) => found,
                    Err(_) => {
                        Attempt::end(&self.home.files);
                        return self.not_signed_in(Trouble::Expired);
                    }
                }
            }
        };
        self.home.connection.works(Service::OpenStreetMap);
        Attempt::end(&self.home.files);
        self.connect(mapper, &tokens.access, attempt.ticket_id);
    }

    /// Someone lets this phone publish in their name.
    fn connect(&mut self, mapper: Mapper, token: &str, ticket_id: Option<String>) {
        crate::diagnostics::record(crate::diagnostics::Event::SignInFinished { ok: true });
        if !self.owner.is_guest() && self.owner.osm_id != mapper.id {
            // Only one can publish. What the other one has published waits for them.
            self.home.permits.give_back(self.owner.osm_id);
        }
        if let Err(error) = self.home.permits.save(mapper.id, token) {
            self.notice(format!("You have to sign in again next time: {error}"));
        }
        let owner = Owner {
            osm_id: mapper.id,
            name: mapper.name,
        };
        self.go_on_as(owner, self.active.clone());
        // What was to end before may have waited for this.
        self.home.permits.end_all();
        self.go_back_to(ticket_id);
    }

    /// Turns Pinhole AI on, which takes some seconds. The app stays usable.
    fn activate(&mut self) {
        if self.activation.is_some() || self.active.is_some() {
            return;
        }
        (self.home.tell)(News::Activating(true));
        let result = Arc::new(OnceLock::new());
        self.activation = Some(Arc::clone(&result));
        let (address, files) = (self.home.address.clone(), self.home.files.clone());
        let nudge = Arc::clone(&self.nudge);
        thread::spawn(move || {
            result.get_or_init(|| device::activate(&address, &files));
            nudge();
        });
    }

    fn look_at_activation(&mut self) {
        let result = self.activation.as_ref().and_then(|result| result.get());
        let Some(result) = result.cloned() else {
            return;
        };
        self.activation = None;
        (self.home.tell)(News::Activating(false));
        match result {
            Ok(active) => self.activated(active),
            Err(device::Trouble::TooOld) => self.wait_for_update(),
            Err(trouble) => (self.home.tell)(News::NotActivated(trouble)),
        }
    }

    fn activated(&mut self, active: Activated) {
        if let Err(error) = session::save(&self.home.credentials, &active) {
            self.notice(format!(
                "You have to turn Pinhole AI on again next time: {error}"
            ));
        }
        self.go_on_as(self.owner.clone(), Some(active));
    }

    /// To where someone was when they signed in.
    fn go_back_to(&self, ticket_id: Option<String>) {
        if let Some(ticket_id) = ticket_id.filter(|id| self.local.record(id).is_some()) {
            (self.home.tell)(News::GoOn(ticket_id));
        }
    }

    fn sign_out(&mut self) {
        self.home.permits.give_back(self.owner.osm_id);
        self.go_on_as(Owner::default(), self.active.clone());
    }

    fn deactivate(&mut self) {
        let Some(active) = &self.active else {
            return;
        };
        match Server::new(&self.home.address, Some(&active.token)).deactivate() {
            Ok(()) | Err(Error::SignedOut) => self.left_pinhole(),
            // Otherwise, the answers would stay there, and nobody could delete them any more.
            Err(error) => self.notice(format!("Pinhole AI is still on: {error}")),
        }
    }

    /// Deletes all photos and places. The connections stay.
    fn delete_all(&mut self) {
        self.local.close();
        self.photos.close();
        self.held.clear();
        let deleted = library::delete(&self.home.files, &self.home.cache);
        if deleted.is_err() {
            library::give_up_deleting(&self.home.files);
        }
        self.go_on_as(self.owner.clone(), self.active.clone());
        match deleted {
            Ok(()) => {
                (self.home.tell)(News::Deleted);
                self.show();
            }
            Err(error) => self.notice(format!(
                "Not everything is deleted. Please try it again: {error}"
            )),
        }
    }

    fn choose_ai(&mut self, choice: Choice) {
        self.ai = choice;
        choice.save(&self.home.files);
        (self.home.tell)(News::Ai(choice));
        self.reading.insist();
        self.show();
    }

    fn connect_plan(&mut self, another: bool) {
        // Whoever connects a plan wants to use it. They can change that later.
        if self.plan.plan.is_none() && self.ai.first != Ai::ChatGpt {
            self.choose_ai(Choice { first: Ai::ChatGpt });
        }
        match self.home.chatgpt.connect(another) {
            Ok(page) if chatgpt::is_browsed_alone(&page) => {}
            Ok(page) => (self.home.tell)(News::Browse(page)),
            Err(error) => self.notice(format!("cannot start signing in: {error}")),
        }
    }

    fn disconnect_plan(&self) {
        let tell = tell_unconfirmed(&self.home.tell);
        self.home.chatgpt.disconnect(tell);
    }

    /// Tells what is new about the mapper's ChatGPT plan, and goes on with the photos if it can be used
    /// now, or if it is gone and ours counts again.
    fn look_after_plan(&mut self) {
        let changes = Some(self.home.chatgpt.changes());
        if self.plan_changes == changes {
            return;
        }
        self.plan_changes = changes;
        let view = self.home.chatgpt.view();
        if view == self.plan {
            return;
        }
        let state = |view: &chatgpt::View| view.plan.as_ref().map(|plan| plan.stop);
        let is_news = state(&view) != state(&self.plan);
        self.plan = view.clone();
        (self.home.tell)(News::Plan(view));
        if is_news {
            self.reading.insist();
            self.show();
        }
    }

    fn work(&mut self, commands: &Receiver<Command>) {
        loop {
            self.look_after_plan();
            self.look_after_new_photos();
            self.carry_out();
            self.count_what_is_sent();
            self.look_after_connection();
            let command = match self.wait() {
                Some(wait) => match commands.recv_timeout(wait) {
                    Ok(command) => command,
                    Err(RecvTimeoutError::Timeout) => {
                        self.finish_code();
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match commands.recv() {
                    Ok(command) => command,
                    Err(_) => return,
                },
            };
            match command {
                Command::End => return,
                Command::Nudge => self.nudged(),
                _ if self.too_old => {}
                command => {
                    let picked = match &command {
                        Command::Add { photos, .. } => photos.len(),
                        _ => 0,
                    };
                    self.obey(command);
                    if picked > 0 {
                        self.home.transfer.copied(picked, self.waiting.len());
                    }
                }
            }
            self.finish_code();
        }
    }

    /// How long nothing has to be done. None if that is until the next command.
    fn wait(&self) -> Option<Duration> {
        let until = |at: Instant| at.saturating_duration_since(Instant::now());
        let now = Duration::ZERO;
        let all = [
            self.code.as_ref().map(|_| self.code_at.map_or(now, until)),
            (!self.acts.is_empty())
                .then(|| self.act_at.map(until))
                .flatten(),
            (!self.waiting.is_empty() && self.adding.current.is_none())
                .then(|| self.add_at.map_or(now, until)),
            self.home.chatgpt.is_connecting().then_some(TICK),
            self.home.connection.is_uncertain().then_some(SOON),
        ];
        all.into_iter().flatten().min()
    }

    fn finish_code(&mut self) {
        let is_due = self.code_at.is_none_or(|at| at <= Instant::now());
        if let Some(code) = self.code.clone().filter(|_| is_due) {
            self.finish_sign_in(&code);
        }
    }

    /// Another thread has changed something.
    fn nudged(&mut self) {
        if self.is_signed_in && self.publisher.is_refused() {
            return self.refused();
        }
        match self.allowance.verdict() {
            Some(Verdict::SignedOut) => return self.left_pinhole(),
            Some(Verdict::TooOld) if !self.too_old => return self.wait_for_update(),
            _ => {}
        }
        self.look_at_activation();
        if self.reading.has_spent() {
            self.allowance.refresh();
        }
        for walk_id in self.reading.mapped() {
            let is_there = |id: &&String| {
                self.local
                    .record(id)
                    .is_some_and(|record| record.walk_id == walk_id)
            };
            let tickets: Vec<_> = self.around.iter().filter(is_there).cloned().collect();
            for id in tickets {
                self.show_places(&id);
            }
        }
        self.show();
    }

    fn look_after_connection(&mut self) {
        let trouble = self.home.connection.trouble();
        if trouble.is_some() || self.offline {
            self.offline = trouble.is_some();
            (self.home.tell)(News::Offline(trouble));
        }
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
            (self.home.tell)(News::Here(self.here.clone()));
        }
    }

    /// Makes a ticket for the next photo, and tells the app how it went with the last one.
    fn look_after_new_photos(&mut self) {
        while let Some((photo, result)) = self.adding.finished() {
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
        self.home.transfer.waits(self.waiting.len());
    }

    fn obey(&mut self, command: Command) {
        match command {
            Command::SignIn(ticket_id) => self.sign_in(ticket_id),
            Command::Return(link) => self.returned(&link),
            Command::SignOut => self.sign_out(),
            Command::Activate => self.activate(),
            Command::Deactivate => self.deactivate(),
            Command::DeleteAll => self.delete_all(),
            Command::ConnectPlan { another } => self.connect_plan(another),
            Command::ChooseAi(choice) => self.choose_ai(choice),
            Command::GiveUpPlan => self.home.chatgpt.give_up(),
            Command::DisconnectPlan => self.disconnect_plan(),
            Command::TryPlanAgain => self.home.chatgpt.try_again(),
            Command::Add { walk_id, photos } => self.pick(walk_id, &photos),
            Command::AddExample => self.add_example(),
            // They are not there at once.
            Command::Thumbnails(photos) => {
                for sha256 in photos {
                    if self.here.sharp.contains(&sha256)
                        && let Some(small) = thumbnails::again(&sha256, &self.photos)
                    {
                        (self.home.tell)(News::Thumbnail(sha256, small));
                    }
                }
            }
            Command::Enlarge(sha256) => {
                if let Some((path, bytes)) = self.photos.large(&sha256) {
                    (self.home.tell)(News::Large(sha256, path, bytes));
                } else {
                    thumbnails::enlarge(sha256, &self.outbox, &self.photos, &self.home.tell);
                }
            }
            Command::Act(decided) | Command::Release(decided) => {
                self.held.remove(&decided.id);
                self.decide(decided);
            }
            Command::Hold(decided) => {
                // After a restart in between, it may be known from its file.
                self.acts.retain(|known| known.id != decided.id);
                self.held.insert(decided.id);
            }
            Command::KnowsPublishing
            | Command::EndOffer
            | Command::ShowFrom(_)
            | Command::EndUpdate => {}
            Command::TakeBack(decided) => {
                self.held.remove(&decided.id);
                self.acts.retain(|known| known.id != decided.id);
            }
            Command::Places(ticket_id) => {
                self.around.insert(ticket_id.clone());
                self.show_places(&ticket_id);
                self.reading.look_around(ticket_id);
            }
            Command::Tiles(tiles) => self.painter.want(tiles),
            Command::Survey(block) => self.scout.want(block),
            Command::EditPlace(place) => self.edit_place(place),
            Command::Locate(true) => location::watch(&self.home.tell),
            Command::Locate(false) => location::stop(),
            Command::Edits(wishes) => {
                if wishes.contains(&Wish::Newest)
                    && let Some(edits) = self.remembered_edits()
                {
                    (self.home.tell)(News::RememberedEdits(edits));
                }
                self.publisher.want_edits(wishes);
            }
            Command::Read(ticket_id) => {
                let retry = |record: &mut Record| record.retry(new_id(), now_ms());
                match self.local.change(&ticket_id, retry) {
                    Err(local::Trouble::Failed(error)) => self.notice(error.to_string()),
                    Err(local::Trouble::Refused(error)) => self.notice(error.to_string()),
                    Err(local::Trouble::Gone) | Ok(_) => self.reading.insist(),
                }
                self.show();
            }
            Command::Visible(visible) => {
                self.reading.set_visible(visible);
                if visible {
                    self.allowance.refresh();
                    self.publisher.look();
                    self.home.permits.end_all();
                }
            }
            Command::SendAgain => self.publisher.look(),
            Command::Nudge | Command::End => {}
        }
        self.add_at = None;
        self.add_pause = FIRST_PAUSE;
    }

    fn decide(&mut self, decided: Decided) {
        // After a restart, it may be known from its file.
        if !self.acts.iter().any(|known| known.id == decided.id) {
            self.acts.push_back(decided);
        }
        self.act_at = None;
    }

    fn pick(&mut self, walk_id: String, photos: &[FileHandle]) {
        crate::diagnostics::record(crate::diagnostics::Event::Import {
            count: photos.len(),
        });
        let (mut failed, mut left_out) = (0, LeftOut::default());
        let mut is_full = false;
        // The ticket keeps the original hash even after we replace the file with a smaller JPEG.
        let mut queued: HashSet<_> = self.waiting.iter().map(|p| p.sha256.clone()).collect();
        for photo in photos {
            let saved = photo.read_bytes().and_then(|bytes| {
                match Taken::of_photo(&bytes) {
                    Taken::At(_) => {
                        let hash = pinhole_ai::photo::hash(&bytes);
                        if queued.contains(&hash) || self.reuse_photo(&hash) {
                            self.duplicates += 1;
                        } else {
                            self.outbox.add_hashed(&walk_id, &bytes, &hash)?;
                            queued.insert(hash);
                        }
                    }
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
            (self.home.tell)(News::LeftOut(left_out));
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
        self.show();
        self.report_duplicates();
    }

    fn reuse_photo(&mut self, hash: &str) -> bool {
        let Some((id, state)) = self.local.ticket_for_photo(hash) else {
            return false;
        };
        if state == TicketState::Skipped {
            match self.local.change(&id, |record| record.reopen(now_ms())) {
                Ok(_) => self.reading.look(),
                Err(local::Trouble::Gone) => return false,
                Err(local::Trouble::Failed(error)) => self.notice(error.to_string()),
                Err(local::Trouble::Refused(_)) => {}
            }
        }
        // A previous import may have stopped between saving the ticket and moving the file.
        self.photos.is_sharp(hash)
    }

    /// Puts the example in line like a picked photo. One is enough.
    fn add_example(&mut self) {
        let is_ours = |record: &Record| record.is_example().then_some(());
        let is_there = self.waiting.iter().any(|photo| photo.walk_id == EXAMPLE);
        if !is_there
            && self.local.each(is_ours).is_empty()
            && let Err(error) = self.outbox.add(EXAMPLE, &example::photo())
        {
            self.notice(format!("This phone cannot save the example: {error}"));
        }
        self.look_in_outbox(Some(EXAMPLE.into()));
        self.show();
    }

    fn notice(&self, text: String) {
        (self.home.tell)(News::Notice(text));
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
        let new: Vec<_> = waiting
            .iter()
            .filter(|photo| self.asked.insert(photo.sha256.clone()))
            .cloned()
            .collect();
        self.waiting = waiting.into();
        self.added_to.extend(added_to);
        self.look_what_is_here();
        thumbnails::make(new, &self.photos, &self.home.tell);
    }

    /// What the AI that reads photos can do now, if there is one.
    fn reader(&self) -> Reader {
        let plan = self.plan.plan.as_ref();
        let used = self.ai.used(self.active.is_some(), plan.is_some());
        let offer = self.reading.offer();
        match used {
            None => Reader::None,
            // A server without an AI is the same as none at all.
            Some(Ai::Pinhole) if offer.as_ref().is_some_and(|it| it.models.is_none()) => {
                Reader::None
            }
            Some(Ai::ChatGpt) if plan.is_some_and(|plan| plan.stop.is_some()) => Reader::Stopped,
            _ if self.reading.failing().is_some() => Reader::Stopped,
            Some(Ai::Pinhole) if offer.is_some_and(|offer| offer.photos_left == 0) => {
                Reader::UsedUp
            }
            Some(_) => Reader::Ready,
        }
    }

    fn view(&self, record: &Record) -> Ticket {
        self.view_with(record, self.reader())
    }

    fn view_with(&self, record: &Record, reader: Reader) -> Ticket {
        // It needs no AI.
        let reader = if record.is_example() {
            Reader::Ready
        } else {
            reader
        };
        let mut ticket = record.view(reader, self.reading.is_doing(&record.id));
        let mut photos = record.photos.iter();
        if ticket.turn != Turn::None && !photos.all(|photo| self.photos.is_sharp(&photo.sha256)) {
            // This phone cannot read what it does not have.
            ticket.turn = Turn::None;
        }
        let sending = record.on_its_way();
        if let Some(sending) = sending.filter(|sending| sending.by == SentBy::Phone)
            && !self.may_send(sending)
        {
            ticket.problem = Some(if self.is_signed_in {
                let name = sending.author.and_then(|author| self.names.get(&author));
                words::other_account(name.map(String::as_str))
            } else {
                words::NOT_CONNECTED.into()
            });
            ticket.problem_is_error = true;
        }
        ticket
    }

    /// Whether this edit can go out now, which is only in the name of its author.
    fn may_send(&self, sending: &Sending) -> bool {
        self.is_signed_in && sending.author == Some(self.owner.osm_id)
    }

    /// Tells the app everything about all photos.
    fn show(&mut self) {
        let failing = self.reading.failing();
        if self.failing != failing {
            self.failing.clone_from(&failing);
            let why = failing.map(|code| explain(&code).to_owned());
            (self.home.tell)(News::Failing(why));
        }
        let mut tickets = HashMap::<String, Vec<Ticket>>::new();
        let reader = self.reader();
        self.show_removals();
        for record in self.local.records() {
            if record.removes {
                continue;
            }
            let ticket = self.view_with(&record, reader);
            tickets.entry(record.walk_id).or_default().push(ticket);
        }
        let walks = self.local.walks().into_iter();
        let walks = walks.filter_map(|walk| {
            let own = tickets.remove(&walk.id).unwrap_or_default();
            (walk.id != WITHOUT_PHOTO || !own.is_empty()).then(|| walk_with(&walk, own))
        });
        let local = self.waiting.iter().map(|photo| LocalPhoto {
            walk_id: photo.walk_id.clone(),
            sha256: photo.sha256.clone(),
            captured_local: photo.captured_local.clone(),
        });
        let mut added_to = std::mem::take(&mut self.added_to);
        let mut news = News::Everything {
            walks: walks.collect(),
            local: local.collect(),
            added_to: added_to.pop(),
        };
        self.is_new = false;
        // Hardly ever, someone picks photos twice at once.
        while let Some(walk_id) = added_to.pop() {
            if let News::Everything { walks, local, .. } = &news {
                let more = News::Everything {
                    walks: walks.clone(),
                    local: local.clone(),
                    added_to: Some(walk_id),
                };
                (self.home.tell)(std::mem::replace(&mut news, more));
            }
        }
        (self.home.tell)(news);
    }

    /// Tells which places are on their way off the map, if that has changed.
    fn show_removals(&mut self) {
        let mut removals = self
            .local
            .each(|record| record.removes.then(|| record.clone()));
        removals.sort_by(|a, b| (a.updated_at, &a.id).cmp(&(b.updated_at, &b.id)));
        let removals: Vec<_> = removals.iter().map(|record| self.view(record)).collect();
        if self.removals.as_ref() != Some(&removals) {
            self.removals = Some(removals.clone());
            (self.home.tell)(News::Removals(removals));
        }
    }

    /// Carries out what the mapper decided.
    fn carry_out(&mut self) {
        while let Some(decided) = self.acts.front().cloned() {
            if self.too_old || self.act_at.is_some_and(|at| at > Instant::now()) {
                return;
            }
            self.act_at = None;
            if let Err(error) = self.act(&decided) {
                self.notice(error.to_string());
                self.act_at = Some(Instant::now() + FIRST_PAUSE * 5);
            }
        }
    }

    /// Tells Android how many places are on their way, so that they go out even if the mapper leaves the app now.
    fn count_what_is_sent(&self) {
        let publishes = |act: &&Decided| {
            let is_edit = matches!(act.act, Act::Done | Act::RemovePlace(_));
            is_edit && act.osm_id == self.owner.osm_id && act.walk_id != EXAMPLE
        };
        let decided = self.held.len() + self.acts.iter().filter(publishes).count();
        let is_ours = |record: &Record| {
            let sending = record.on_its_way()?;
            (sending.by == SentBy::Phone && self.may_send(sending)).then_some(())
        };
        let ready = self.local.each(is_ours).len();
        let can_send = self.is_signed_in && !self.too_old;
        let all = if can_send { decided + ready } else { 0 };
        self.home.transfer.sends(all);
    }

    fn act(&mut self, decided: &Decided) -> local::Result<()> {
        let id = &decided.ticket_id;
        if decided
            .after
            .as_ref()
            .is_some_and(|after| self.refused.contains(after))
        {
            // The mapper has heard of it already.
            self.refuse(id);
            return Ok(());
        }
        let area = match &decided.act {
            Act::Place(_) => match self.local.record(id) {
                Some(record) => self.local.area(&record.walk_id)?.map(|(_, area)| area),
                None => None,
            },
            _ => None,
        };
        let now = now_ms();
        if decided.act == Act::Remove {
            return self.remove(decided);
        }
        if let Act::RemovePlace(place) = &decided.act {
            return self.remove_place(decided, place);
        }
        let (is_signed_in, me) = (self.is_signed_in, self.owner.osm_id);
        let step = |record: &mut Record, others: &[&Record]| {
            // The one before has changed the ticket, which the mapper could not see yet.
            let before = decided
                .after
                .as_ref()
                .and_then(|after| record.was_handled(after));
            let seen = before.map_or(decided.revision, |before| before.max(decided.revision));
            record.handle(&decided.id, seen, |record| match &decided.act {
                Act::Place(answer) => record.answer_place(answer, area.as_ref(), now),
                Act::Decide(decide) => record.decide(decide, now),
                Act::Done if record.is_example() => record.finish_example(now),
                // Only the app of a mapper lets them publish.
                Act::Done if decided.osm_id == GUEST => Err(record::Error::Undecided),
                Act::Done => record.done(new_id(), decided.osm_id, others.iter().copied(), now),
                Act::TakeBack => {
                    let author = record.on_its_way().and_then(|sending| sending.author);
                    // It is on its way right now.
                    if is_signed_in && author == Some(me) {
                        return Err(record::Error::Sending);
                    }
                    record.take_back(now)
                }
                Act::Skip => record.skip(now),
                Act::Reopen => record.reopen(now),
                Act::Remove | Act::RemovePlace(_) => Ok(()),
            })
        };
        match self.local.change_among(id, step) {
            Ok((record, _)) => {
                // Without "Publish", nothing is left of it.
                let is_over = record.removes && record.on_its_way().is_none();
                if is_over {
                    self.local.remove(id)?;
                }
                self.forget(decided);
                if record.removes {
                    self.show_removals();
                }
                if decided.act == Act::Done && !record.is_example() {
                    self.publisher.look();
                }
                let ticket = Box::new(self.view(&record));
                (self.home.tell)(News::Saved(ticket));
            }
            Err(local::Trouble::Gone) => self.refuse(id),
            Err(local::Trouble::Refused(error)) => {
                self.notice(format!("Not saved: {error}"));
                self.refuse(id);
            }
            Err(local::Trouble::Failed(error)) => return Err(error),
        }
        Ok(())
    }

    /// The first decision is in the database, so its file can go. If it stays, the decision is tried again, which
    /// does nothing.
    fn forget(&mut self, decided: &Decided) {
        #[expect(clippy::let_underscore_must_use, reason = "see above")]
        let _ = self.decisions.remove(decided);
        self.acts.pop_front();
    }

    /// Save the starting version before opening the editor. All later decisions use the
    /// same journal as photo edits, even if the app is closed before the first save.
    fn edit_place(&mut self, place: Element) {
        let known = self.local.each(|record| {
            let object = record.object.as_ref()?;
            (record.walk_id == WITHOUT_PHOTO && object.object == place.object).then(|| {
                (
                    record.id.clone(),
                    record.removes || record.state == TicketState::Ready,
                )
            })
        });
        let id = match known.into_iter().next() {
            Some((_, true)) => return,
            Some((id, false)) => id,
            None => {
                let id = new_id();
                let record = Record::map_edit(id.clone(), place, now_ms());
                let walk = local::Walk {
                    id: WITHOUT_PHOTO.into(),
                    created_at: 0,
                };
                if let Err(error) = self.local.add(&walk, record) {
                    self.notice(format!("Cannot start editing: {error}"));
                    return;
                }
                id
            }
        };
        self.show();
        (self.home.tell)(News::Editing(id));
    }

    /// Takes a place off the map that is not there any more. If this is repeated because the app was closed in between,
    /// the place is gone already, and nothing happens.
    fn remove_place(&mut self, decided: &Decided, place: &Element) -> local::Result<()> {
        let (id, now) = (&decided.ticket_id, now_ms());
        let new = || {
            if decided.osm_id == GUEST {
                // Only the app of a mapper lets them publish.
                return Err(record::Error::Undecided);
            }
            let mut record = Record::removal(id.clone(), place.clone(), now)?;
            record.done(new_id(), decided.osm_id, [], now)?;
            Ok(record)
        };
        let known = self.local.record(id);
        let is_new = known.is_none();
        let record = match known.map_or_else(new, Ok) {
            Ok(record) => record,
            Err(error) => {
                self.notice(format!("Not saved: {error}"));
                self.refuse(id);
                return Ok(());
            }
        };
        let ticket = Box::new(self.view(&record));
        if is_new {
            let walk = local::Walk {
                id: WITHOUT_PHOTO.into(),
                created_at: 0,
            };
            self.local.add(&walk, record)?;
        }
        self.forget(decided);
        self.show_removals();
        (self.home.tell)(News::Saved(ticket));
        self.publisher.look();
        Ok(())
    }

    /// Deletes a photo with everything about it.
    fn remove(&mut self, decided: &Decided) -> local::Result<()> {
        let id = &decided.ticket_id;
        let record = self.local.record(id);
        if let Some(record) = &record {
            if let Err(error) = record.check_removable() {
                self.notice(format!("Not saved: {error}"));
                self.refuse(id);
                return Ok(());
            }
            self.local.remove(id)?;
            for photo in &record.photos {
                self.photos.remove(&photo.sha256);
            }
        }
        self.forget(decided);
        self.look_what_is_here();
        (self.home.tell)(News::Removed(id.clone()));
        Ok(())
    }

    /// The first decision, which is about this ticket, was not possible. The later ones about it were made in
    /// the belief that this one counts. "Publish" would send something else without it.
    fn refuse(&mut self, ticket_id: &str) {
        if let Err(error) = self.decisions.remove_all(ticket_id) {
            self.notice(format!("cannot forget what was not saved: {error}"));
        }
        let ticket = self.local.record(ticket_id);
        let ticket = ticket.map(|record| Box::new(self.view(&record)));
        let all = std::mem::take(&mut self.acts);
        let (gone, left): (VecDeque<_>, _) = all
            .into_iter()
            .partition(|decided| decided.ticket_id == ticket_id);
        self.acts = left;
        for decided in gone {
            self.refused.insert(decided.id);
            (self.home.tell)(News::NotSaved(decided.ticket_id, ticket.clone()));
        }
    }

    /// Tells what is around a photo, if that is known.
    fn show_places(&self, ticket_id: &str) {
        let Some(record) = self.local.record(ticket_id) else {
            return;
        };
        let area = self.local.area(&record.walk_id).ok().flatten();
        if let Some((_, area)) = area {
            let places = record.around(Some(&area));
            (self.home.tell)(News::Places(ticket_id.to_owned(), places));
        }
    }

    fn remembered_edits(&self) -> Option<Edits> {
        let file = publisher::edits_file(&self.home.cache, self.owner.osm_id);
        serde_json::from_slice(&fs::read(file).ok()?).ok()
    }

    fn added(&mut self, photo: &Waiting, result: Result<bool, adding::Trouble>) {
        crate::diagnostics::record(crate::diagnostics::Event::Imported { ok: result.is_ok() });
        match result {
            Ok(was_known) => {
                self.home.transfer.worked();
                self.duplicates += usize::from(was_known);
                self.home
                    .transfer
                    .added(self.waiting.len().saturating_sub(1));
                self.reading.look();
            }
            Err(adding::Trouble::NoLocation(is_blank)) => {
                (self.home.tell)(News::LeftOut(LeftOut::one(is_blank)));
                self.photos.remove(&photo.sha256);
            }
            Err(adding::Trouble::BadPhoto(why)) => {
                self.notice(format!("A photo was not accepted: {why}"));
                self.photos.remove(&photo.sha256);
            }
            Err(adding::Trouble::Later(why)) => {
                self.notice(why);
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
        self.look_what_is_here();
        self.show();
        self.report_duplicates();
    }

    fn report_duplicates(&mut self) {
        if self.waiting.is_empty() && self.duplicates > 0 {
            let photos = crate::labels::count(self.duplicates, "photo");
            self.notice(format!("Skipped {photos} added before"));
            self.duplicates = 0;
        }
    }
}

impl Drop for Worker {
    /// The app can be opened again before all of its other threads have noticed that it was closed. They must
    /// not change anything any more.
    fn drop(&mut self) {
        self.local.close();
    }
}

fn tell_unconfirmed(tell: &Tell) -> impl FnOnce(bool) + Send + 'static {
    let tell = Arc::clone(tell);
    move |is_confirmed| {
        if !is_confirmed {
            tell(News::Notice(
                "ChatGPT is disconnected from this phone, but OpenAI did not confirm it. You can \
                 also disconnect Pinhole in ChatGPT's settings."
                    .into(),
            ));
        }
    }
}

/// A walk with its tickets, in the order in which their photos were taken.
fn walk_with(walk: &local::Walk, mut tickets: Vec<Ticket>) -> WalkDetail {
    tickets.sort_by_cached_key(|ticket| {
        let photo = ticket.photos.first();
        let time = photo.and_then(|photo| photo.captured_local.clone());
        (
            time.is_none(),
            time,
            photo.map(|photo| photo.sha256.clone()),
            ticket.id.clone(),
        )
    });
    let count = |is: &dyn Fn(&Ticket) -> bool| {
        u32::try_from(tickets.iter().filter(|ticket| is(ticket)).count()).unwrap_or(u32::MAX)
    };
    let photos = tickets.iter().flat_map(|ticket| &ticket.photos);
    let covers = photos.clone().take(6).map(|photo| Cover {
        id: photo.id.clone(),
        sha256: photo.sha256.clone(),
        captured_local: photo.captured_local.clone(),
    });
    let time = chrono::DateTime::from_timestamp_millis(walk.created_at).unwrap_or_default();
    let is_open = |ticket: &Ticket| {
        matches!(
            ticket.state,
            TicketState::NeedsChoice | TicketState::NeedsReview
        )
    };
    WalkDetail {
        walk: Walk {
            id: walk.id.clone(),
            title: None,
            created_at: time.to_rfc3339(),
            first_captured_local: photos
                .filter_map(|photo| photo.captured_local.clone())
                .min(),
            photo_count: count(&|_| true),
            unread_count: count(&|ticket| ticket.state == TicketState::Working),
            to_check_count: count(&is_open),
            ready_count: count(&|ticket| ticket.state == TicketState::Ready),
            sending_count: count(&|ticket| {
                ticket.state == TicketState::Ready && ticket.outcome() == Outcome::Sent
            }),
            sent_count: count(&|ticket| ticket.state == TicketState::Sent),
            covers: covers.collect(),
        },
        tickets,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_age_is_there_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(saved_oldness(folder.path()), None);
        for age in Age::ALL {
            save_oldness(folder.path(), age);
            assert_eq!(saved_oldness(folder.path()), Some(age));
        }
        cache::write(&oldness(folder.path()), b"?");
        assert_eq!(saved_oldness(folder.path()), None);
    }
}
