//! Keeps everything that is on this phone, on one background thread: new photos, what is known about them, and
//! what the mapper decides. Whatever takes long or needs a connection has threads of its own, and tells this one
//! when there is something new.

use std::{
    collections::{HashMap, HashSet, VecDeque},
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
    Account, Cover, Edits, Outcome, Places, SignedIn, Taken, Ticket, TicketState, Walk, WalkDetail,
};
use pinhole_core::record::Record;
use rune::{FileHandle, credentials::Credentials};

use crate::{
    adding::{self, Adding},
    ai::{Ai, Choice},
    atlas::{Atlas, Painter},
    background::Transfer,
    cache,
    card_map::Quiet,
    chatgpt::{self, ChatGpt},
    connection::{Connection, SOON},
    courier::{self, Courier, Verdict},
    decisions::{Act, Decided, Decisions},
    edits::{Answer, Wish},
    local::{self, Local, now_ms},
    map::{Piece, TileId},
    outbox::{Outbox, Waiting, new_id},
    owner::{self, GUEST, Owner},
    photos::{Here, Photos},
    reading::Reading,
    server::{Error, Server},
    session::{self, Proof, Trouble, read_dev_link, read_link},
    thumbnails,
};

pub enum Command {
    /// Photos the mapper picked for a new or existing walk.
    Add {
        walk_id: String,
        photos: Vec<FileHandle>,
    },
    /// Get small photos of this owner, by their hashes.
    Thumbnails {
        osm_id: i64,
        photos: Vec<String>,
    },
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
    /// List all places around a ticket's photo.
    Places(String),
    /// Fetch pieces of the map.
    Tiles(Vec<Piece>),
    /// All that the pages about the mapper's edits want now, most urgent first.
    Edits(Vec<Wish>),
    /// Read a photo again after a failure, or one that the mapper began to check by hand.
    Read(String),
    /// Whether the app is on the screen.
    Visible(bool),
    /// Sign in, and then come back to this ticket if there is one.
    SignIn(Option<String>),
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
        /// Whether what the server had before is still missing.
        is_partial: bool,
    },
    /// What our server says about whoever is signed in.
    Account(Account),
    /// These are not added, and not kept either.
    LeftOut(LeftOut),
    /// By the photo's hash.
    Thumbnail(String, Vec<u8>),
    /// By the photo's hash, too, with the file that has it.
    Large(String, PathBuf, Vec<u8>),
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
    /// Someone on this phone has confirmed what publishing means.
    KnowsPublishing,
    /// This phone has not offered yet to show the progress in a notification.
    MayOffer,
    /// The server only works with newer versions of the app, or a newer one was here before.
    TooOld,
    /// Whose photos and places these are.
    Owner {
        owner: Owner,
        is_signed_in: bool,
        /// Whether everything that was on the screen belongs to them now.
        took_over: bool,
    },
    /// Signing in did not work.
    NotSignedIn(Trouble),
    /// The ticket from which the mapper signed in.
    GoOn(String),
}

/// Whether the mapper's AI budget is not enough for another photo.
pub fn is_used_up(account: &Account) -> bool {
    account.photos_left == Some(0)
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
    pub atlas: Arc<Atlas>,
    pub connection: Arc<Connection>,
}

pub struct Worker {
    home: Home,
    nudge: Nudge,
    painter: Painter,
    owner: Owner,
    session: Option<SignedIn>,
    /// Whether only an update of the app helps. Nothing happens until then.
    too_old: bool,
    /// The code from the browser, until there is a session for it.
    code: Option<String>,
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
    courier: Courier,
    decisions: Decisions,
    /// Decisions to carry out, in this order. All of them are saved.
    acts: VecDeque<Decided>,
    act_at: Option<Instant>,
    /// The IDs of decisions that were not possible, and of those that built on them.
    refused: HashSet<String>,
    /// Whose account was deleted a moment ago.
    deleted: Option<i64>,
    /// The tickets around which the mapper has looked.
    around: HashSet<String>,
    /// As the app knows it.
    here: Here,
    /// Whether the app does not know everything yet.
    is_new: bool,
    offline: bool,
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

/// The ticket from which the mapper signed in. Android may stop the app while the browser is open.
fn goes_on_at(files: &Path) -> PathBuf {
    files.join("signing-in-at")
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
    let photos_of = |osm_id| {
        let own = session::folder(osm_id);
        Photos::new(&files.join(&own), &cache.join(&own))
    };
    for mut command in commands {
        let mut taken_back = None;
        match &mut command {
            Command::Thumbnails { osm_id, photos } => {
                let all = photos_of(*osm_id);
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

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// How often to look whether the browser is back from OpenAI.
const TICK: Duration = Duration::from_millis(150);

/// Opens someone's file. Without it, there is nothing that the app could do, so this waits until it works. None
/// if a newer version of the app has used it.
fn open(home: &Home, osm_id: i64) -> Option<Arc<Local>> {
    let folder = home.files.join(session::folder(osm_id));
    let mut is_first = true;
    loop {
        match Local::open(&folder) {
            Ok(local) => {
                if local.was_damaged {
                    (home.tell)(News::Notice(
                        "What was saved about your photos is damaged, so the app started a new list. Your \
                         photos are still on this phone."
                            .into(),
                    ));
                }
                return Some(Arc::new(local));
            }
            Err(local::Error::TooNew) => return None,
            Err(error) => {
                if std::mem::take(&mut is_first) {
                    (home.tell)(News::Notice(error.to_string()));
                }
                thread::sleep(FIRST_PAUSE * 2);
            }
        }
    }
}

impl Worker {
    /// Everyone has folders of their own. None if only an update of the app helps.
    fn new(
        home: Home,
        nudge: Nudge,
        painter: Painter,
        owner: Owner,
        session: Option<SignedIn>,
    ) -> Option<Self> {
        let own = session::folder(owner.osm_id);
        let local = open(&home, owner.osm_id)?;
        let photos = Photos::new(&home.files.join(&own), &home.cache.join(&own));
        let who = session.as_ref();
        Some(Self {
            adding: Adding::start(&local, &photos, &nudge),
            reading: Reading::start(&home, who, owner.osm_id, &local, &photos, &nudge),
            courier: Courier::start(&home, who, &local, &photos, &nudge),
            outbox: Outbox::new(home.files.join(&own).join("outbox")),
            decisions: Decisions::new(&home.files, owner.osm_id),
            ai: Choice::load(&home.files, owner.osm_id),
            local,
            photos,
            nudge,
            painter,
            owner,
            session,
            too_old: false,
            code: None,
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
            deleted: None,
            around: HashSet::new(),
            here: Here::default(),
            is_new: true,
            offline: false,
            plan: chatgpt::View::default(),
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
        if !was_offered(&files).exists() {
            tell(News::MayOffer);
        }
        let nudges = saved.clone();
        let nudge: Nudge = Arc::new(move || {
            #[expect(clippy::let_underscore_must_use, reason = "the app is closing")]
            let _ = nudges.send(Command::Nudge);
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
        let session = session::load(&home.credentials).unwrap_or_else(|error| {
            (home.tell)(News::Notice(format!(
                "cannot read who is signed in: {error}"
            )));
            None
        });
        let mut owner = Owner::load(&home.files);
        if let Some(session) = &session {
            // From before owners were written down, or cut off while signing in.
            owner = Owner {
                osm_id: session.osm_id,
                name: session.name.clone(),
            };
            owner.save(&home.files);
            finish_moving(&home, owner.osm_id);
        }
        let painter = Painter::start(Arc::clone(&home.atlas), &home.cache, Arc::clone(&home.tell));
        let tell = Arc::clone(&home.tell);
        let Some(mut worker) = Self::new(home, nudge, painter, owner, session) else {
            tell(News::TooOld);
            // Decisions are still saved by the other thread.
            return while !matches!(commands.recv(), Ok(Command::End) | Err(_)) {};
        };
        worker.enter(false);
        worker.work(commands);
    }

    /// Tells whose photos these are, and everything about them.
    fn enter(&mut self, took_over: bool) {
        (self.home.tell)(News::Owner {
            owner: self.owner.clone(),
            is_signed_in: self.session.is_some(),
            took_over,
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
        self.look_for_decisions(took_over);
        self.look_in_outbox(None);
        self.look_what_is_here();
        self.show();
    }

    /// Finds what was not carried out before the app was closed.
    fn look_for_decisions(&mut self, took_over: bool) {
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
        self.acts = waiting.clone().into();
        // Otherwise, the app knows better what it is waiting for.
        if !took_over {
            (self.home.tell)(News::Unsent(waiting));
        }
    }

    /// Goes on with someone else, or without an account.
    fn change_owner(&mut self, owner: Owner, session: Option<SignedIn>) {
        let took_over = self.owner.is_guest() && !owner.is_guest();
        self.home.chatgpt.give_up();
        self.home.transfer.reads(0);
        self.home.connection.forget();
        // From here on, no other thread can change anything there.
        self.local.close();
        owner.save(&self.home.files);
        if session.is_some() {
            finish_moving(&self.home, owner.osm_id);
        }
        let new = Self::new(
            self.home.clone(),
            Arc::clone(&self.nudge),
            Painter::start(
                Arc::clone(&self.home.atlas),
                &self.home.cache,
                Arc::clone(&self.home.tell),
            ),
            owner,
            session,
        );
        let deleted = self.deleted;
        match new {
            Some(new) => *self = new,
            None => return self.wait_for_update(),
        }
        self.deleted = deleted;
        self.enter(took_over);
    }

    /// Everything that is left to do waits for a newer app. Photos are safe.
    fn wait_for_update(&mut self) {
        self.too_old = true;
        self.home.transfer.end();
        (self.home.tell)(News::TooOld);
    }

    /// The session has ended by itself. Everything is still here.
    fn signed_out(&mut self) {
        session::forget(&self.home.credentials);
        self.change_owner(self.owner.clone(), None);
    }

    fn proof(&self) -> Proof {
        Proof::new(&self.home.files)
    }

    fn sign_in(&self, ticket_id: Option<&str>) {
        cache::write(
            &goes_on_at(&self.home.files),
            ticket_id.unwrap_or_default().as_bytes(),
        );
        let server = Server::new(&self.home.address, None);
        match self.proof().start() {
            Ok(challenge) => (self.home.tell)(News::Browse(server.sign_in_page(&challenge))),
            Err(error) => self.notice(format!("cannot start signing in: {error}")),
        }
    }

    /// For development only, see [`read_dev_link`].
    fn use_dev_session(&mut self, token: &str) {
        let answer = Server::new(&self.home.address, Some(token)).account();
        match answer {
            Ok(account) => self.signed_in(SignedIn {
                token: token.to_owned(),
                osm_id: account.osm_id,
                name: account.name,
            }),
            Err(_) => self.not_signed_in(Trouble::Failed("the session is not valid".into())),
        }
    }

    fn not_signed_in(&self, trouble: Trouble) {
        (self.home.tell)(News::NotSignedIn(trouble));
    }

    /// Exchanges the code from the browser for a session.
    fn finish_sign_in(&mut self, code: &str) {
        let secret = self.proof().secret().unwrap_or_default();
        let answer = Server::for_signing_in(&self.home.address).finish_sign_in(code, &secret);
        if let Err(error @ Error::Unavailable(_)) = &answer {
            // It is still valid for a while.
            self.code_at = Some(Instant::now() + FIRST_PAUSE);
            self.home.connection.fails(
                crate::connection::Service::Pinhole,
                Instant::now(),
                &error.to_string(),
            );
            return;
        }
        self.code = None;
        self.proof().end();
        match answer {
            Ok(session) => self.signed_in(session),
            Err(Error::TooOld) => self.wait_for_update(),
            Err(_) => self.not_signed_in(Trouble::Expired),
        }
    }

    fn signed_in(&mut self, session: SignedIn) {
        self.end_session();
        // The plan of someone who does not use this phone any more has no business on it.
        if !self.owner.is_guest() && self.owner.osm_id != session.osm_id {
            self.disconnect_plan(self.owner.osm_id);
        }
        if let Err(error) = session::save(&self.home.credentials, &session) {
            self.notice(format!("You have to sign in again next time: {error}"));
        }
        let owner = Owner {
            osm_id: session.osm_id,
            name: session.name.clone(),
        };
        self.change_owner(owner, Some(session));
        let file = goes_on_at(&self.home.files);
        let ticket_id = fs::read_to_string(&file).unwrap_or_default();
        #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
        let _ = fs::remove_file(file);
        if self.local.record(&ticket_id).is_some() {
            (self.home.tell)(News::GoOn(ticket_id));
        }
    }

    /// Tells the server that nobody will use the session again. Nobody waits for that.
    fn end_session(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        let address = self.home.address.clone();
        thread::spawn(move || {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "without a connection, the session ends by itself some day"
            )]
            let _ = Server::new(&address, Some(&session.token)).sign_out();
        });
    }

    fn sign_out(&mut self) {
        self.disconnect_plan(self.owner.osm_id);
        self.end_session();
        session::forget(&self.home.credentials);
        self.change_owner(Owner::default(), None);
    }

    fn delete_account(&mut self) {
        let Some(session) = &self.session else { return };
        let osm_id = session.osm_id;
        match Server::new(&self.home.address, Some(&session.token)).delete_account() {
            Ok(()) => {
                self.home.chatgpt.forget(osm_id);
                self.deleted = Some(osm_id);
                self.session = None;
                session::forget(&self.home.credentials);
                self.change_owner(Owner::default(), None);
                for folder in [&self.home.files, &self.home.cache] {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "there may be none, and the account is gone"
                    )]
                    let _ = fs::remove_dir_all(folder.join(session::folder(osm_id)));
                }
            }
            Err(Error::SignedOut) => self.signed_out(),
            Err(error) => self.notice(format!("Nothing was deleted: {error}")),
        }
    }

    fn choose_ai(&mut self, choice: Choice) {
        self.ai = choice;
        choice.save(&self.home.files, self.owner.osm_id);
        (self.home.tell)(News::Ai(choice));
        self.reading.insist();
        self.show();
    }

    fn connect_plan(&mut self, another: bool) {
        // Whoever connects a plan wants to use it. They can change that later.
        if self.plan.plan.is_none() && self.ai.first != Ai::ChatGpt {
            let first = Ai::ChatGpt;
            self.choose_ai(Choice { first, ..self.ai });
        }
        match self.home.chatgpt.connect(self.owner.osm_id, another) {
            Ok(page) if chatgpt::is_browsed_alone(&page) => {}
            Ok(page) => (self.home.tell)(News::Browse(page)),
            Err(error) => self.notice(format!("cannot start signing in: {error}")),
        }
    }

    fn disconnect_plan(&self, osm_id: i64) {
        self.home
            .chatgpt
            .disconnect(osm_id, tell_unconfirmed(&self.home.tell));
    }

    /// Tells what is new about the mapper's ChatGPT plan, and goes on with the photos if it can be used
    /// now, or if it is gone and ours counts again.
    fn look_after_plan(&mut self) {
        let changes = Some(self.home.chatgpt.changes());
        if self.plan_changes == changes {
            return;
        }
        self.plan_changes = changes;
        let view = self.home.chatgpt.view(self.owner.osm_id);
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
        match self.courier.verdict() {
            Some(Verdict::SignedOut) if self.session.is_some() => return self.signed_out(),
            Some(Verdict::TooOld) if !self.too_old => return self.wait_for_update(),
            _ => {}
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
            Command::SignIn(ticket_id) => self.sign_in(ticket_id.as_deref()),
            Command::Return(link) if read_dev_link(&self.home.address, &link).is_some() => {
                self.use_dev_session(&read_dev_link(&self.home.address, &link).unwrap_or_default());
            }
            // Nobody else can make this app sign in.
            Command::Return(link) if self.proof().secret().is_some() => match read_link(&link) {
                Some(Ok(code)) => {
                    self.code = Some(code);
                    self.code_at = None;
                }
                Some(Err(trouble)) => {
                    self.proof().end();
                    self.not_signed_in(trouble);
                }
                None => {}
            },
            Command::Return(_) => self.not_signed_in(Trouble::Expired),
            Command::SignOut => self.sign_out(),
            Command::DeleteAccount => self.delete_account(),
            Command::ConnectPlan { another } => self.connect_plan(another),
            Command::ChooseAi(choice) => self.choose_ai(choice),
            Command::GiveUpPlan => self.home.chatgpt.give_up(),
            Command::DisconnectPlan => self.disconnect_plan(self.owner.osm_id),
            Command::TryPlanAgain => self.home.chatgpt.try_again(self.owner.osm_id),
            Command::Add { walk_id, photos } => self.pick(walk_id, &photos),
            // They are not there at once.
            Command::Thumbnails { photos, .. } => {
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
            Command::Act(decided) | Command::Release(decided) => self.decide(decided),
            Command::Hold(decided) => {
                if decided.osm_id != self.owner.osm_id {
                    self.take_home(decided);
                }
            }
            Command::KnowsPublishing | Command::EndOffer => {}
            Command::TakeBack(decided) => self.acts.retain(|known| known.id != decided.id),
            Command::Places(ticket_id) => {
                self.around.insert(ticket_id.clone());
                self.show_places(&ticket_id);
                self.reading.look_around(ticket_id);
            }
            Command::Tiles(tiles) => self.painter.want(tiles),
            Command::Edits(wishes) => {
                if wishes.contains(&Wish::Newest)
                    && let Some(edits) = self.remembered_edits()
                {
                    (self.home.tell)(News::RememberedEdits(edits));
                }
                self.courier.want_edits(wishes);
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
                self.courier.set_visible(visible);
            }
            Command::Nudge | Command::End => {}
        }
        self.add_at = None;
        self.add_pause = FIRST_PAUSE;
    }

    /// What was decided for someone else waits in their folder. What was decided a moment before signing in is
    /// this mapper's.
    fn take_home(&mut self, decided: Decided) -> Option<Decided> {
        let old = Decisions::new(&self.home.files, decided.osm_id);
        if decided.osm_id != GUEST || self.session.is_none() {
            if self.deleted == Some(decided.osm_id) {
                old.delete();
            }
            return None;
        }
        let new = Decided {
            osm_id: self.owner.osm_id,
            ..decided.clone()
        };
        if let Err(error) = self
            .decisions
            .save(&new)
            .and_then(|()| old.remove(&decided))
        {
            self.notice(format!(
                "Keep the app open, this phone cannot save: {error}"
            ));
        }
        Some(new)
    }

    fn decide(&mut self, decided: Decided) {
        let decided = if decided.osm_id == self.owner.osm_id {
            Some(decided)
        } else {
            self.take_home(decided)
        };
        // After signing in, it may be known from its file.
        if let Some(decided) = decided
            && !self.acts.iter().any(|known| known.id == decided.id)
        {
            self.acts.push_back(decided);
        }
        self.act_at = None;
    }

    fn pick(&mut self, walk_id: String, photos: &[FileHandle]) {
        let (mut failed, mut left_out) = (0, LeftOut::default());
        let mut is_full = false;
        for photo in photos {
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

    /// Whether there is an AI that reads photos, or will once it can.
    fn has_ai(&self) -> bool {
        let used = self
            .ai
            .used(self.session.is_some(), self.plan.plan.is_some());
        let has_none = || {
            self.reading
                .offer()
                .is_some_and(|offer| offer.models.is_none())
        };
        used.is_some_and(|ai| ai != Ai::Pinhole || !has_none())
    }

    fn view(&self, record: &Record) -> Ticket {
        let mut ticket = record.view(self.has_ai(), self.reading.is_doing(&record.id));
        if ticket.state == TicketState::Ready && self.session.is_none() {
            ticket.problem = Some(pinhole_core::words::NOT_CONNECTED.into());
            ticket.problem_is_error = true;
        }
        ticket
    }

    /// Tells the app everything about all photos.
    fn show(&mut self) {
        let mut tickets = HashMap::<String, Vec<Ticket>>::new();
        for record in self.local.records() {
            let ticket = self.view(&record);
            tickets.entry(record.walk_id).or_default().push(ticket);
        }
        let walks = self.local.walks().into_iter().map(|walk| {
            let own = tickets.remove(&walk.id).unwrap_or_default();
            walk_with(&walk, own)
        });
        let local = self.waiting.iter().map(|photo| LocalPhoto {
            walk_id: photo.walk_id.clone(),
            sha256: photo.sha256.clone(),
            captured_local: photo.captured_local.clone(),
        });
        let mut added_to = std::mem::take(&mut self.added_to);
        let is_partial = self.session.is_some() && !self.courier.is_imported();
        let mut news = News::Everything {
            walks: walks.collect(),
            local: local.collect(),
            added_to: added_to.pop(),
            is_partial,
        };
        self.is_new = false;
        // Hardly ever, someone picks photos twice at once.
        while let Some(walk_id) = added_to.pop() {
            if let News::Everything { walks, local, .. } = &news {
                let more = News::Everything {
                    walks: walks.clone(),
                    local: local.clone(),
                    added_to: Some(walk_id),
                    is_partial,
                };
                (self.home.tell)(std::mem::replace(&mut news, more));
            }
        }
        (self.home.tell)(news);
    }

    /// Carries out what the mapper decided.
    fn carry_out(&mut self) {
        while let Some(decided) = self.acts.front().cloned() {
            if self.too_old || self.act_at.is_some_and(|at| at > Instant::now()) {
                return;
            }
            // It can be about a ticket that is still on its way from the server.
            let is_known = self.local.record(&decided.ticket_id).is_some();
            if !is_known && self.may_still_come() {
                self.act_at = None;
                let Some(n) = self
                    .acts
                    .iter()
                    .position(|act| self.local.record(&act.ticket_id).is_some())
                else {
                    return;
                };
                self.acts.rotate_left(n);
                continue;
            }
            self.act_at = None;
            if let Err(error) = self.act(&decided) {
                self.notice(error.to_string());
                self.act_at = Some(Instant::now() + FIRST_PAUSE * 5);
            }
        }
    }

    /// Whether the server may have tickets that are not here yet. Without a session, they come once the mapper
    /// signs in again.
    fn may_still_come(&self) -> bool {
        !self.owner.is_guest() && !self.local.is_imported().unwrap_or(false)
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
                Act::Done => record.done(new_id(), others.iter().copied(), now),
                Act::Skip => record.skip(now),
                Act::Reopen => record.reopen(now),
                Act::Remove => Ok(()),
            })
        };
        match self.local.change_among(id, step) {
            Ok((record, _)) => {
                self.forget(decided);
                if decided.act == Act::Done {
                    self.courier.look();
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
        let file = courier::edits_file(&self.home.cache, self.owner.osm_id);
        serde_json::from_slice(&fs::read(file).ok()?).ok()
    }

    fn added(&mut self, photo: &Waiting, result: Result<bool, adding::Trouble>) {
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

/// Gives the mapper what was added before they signed in, also if that was cut off the last time.
fn finish_moving(home: &Home, osm_id: i64) {
    if let Err(error) = owner::move_in(&home.files, &home.cache, osm_id) {
        let text = format!("What you did before signing in comes after the next start: {error}");
        (home.tell)(News::Notice(text));
    }
    home.chatgpt
        .move_to(GUEST, osm_id, tell_unconfirmed(&home.tell));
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
