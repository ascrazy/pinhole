//! What the app knows, and how news from the worker changes it.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

use pinhole_core::data::{
    AnswerPlace, Decide, Decision, Location, ObjectId, ObjectType, Photo, Place, PlaceAnswer, Tags,
    Ticket, TicketState, Walk, WalkDetail,
    address::{Addresses, PinAddress, own_address},
};
use pinhole_core::{
    record::{EXAMPLE, WITHOUT_PHOTO, check},
    words,
};
use pinhole_design::{Age, MARGIN, TextSize, Theme};
use pinhole_protocol::Device;
use rune::{
    App, AppHandle, AppSpec, CopyError, Cx, Drag, El, FileHandle, Haptic, HapticOutcome, Image,
    ImageCache, LiveRegion, Phase, PhotoPickerOptions, Share, Spring, TextEdit, Tx,
    credentials::Credentials,
};
use rune_kit::{Kit, NavigationPage, NavigationStack, NavigationStackState};

use crate::{
    ai::{Ai, Choice},
    atlas::Atlas,
    background,
    batch::{self, Batch, Stage},
    cells::{Cell, cells},
    chatgpt::{self, ChatGpt, Stop},
    decisions::Act,
    decisions::Decided,
    details::{Fate, Line, lines},
    device,
    edits::Log,
    example,
    map::{FARTHEST, Piece, Tile, TileId, View, WORLD},
    notifications,
    osm::Site,
    outbox::new_id,
    owner::{GUEST, Owner},
    permits::Permits,
    photos::Here,
    question::{self, Now},
    removal::Removing,
    review::{
        self, Draft, Placing, Progress, Sent as SentPlace, Step, Tab, new_place, place_name,
        to_check,
    },
    screens::{
        OFFLINE, edits, home, locked, map, new_photos, photo, picture, removal, settings, stale,
    },
    server,
    session::Trouble,
    sign::{Pause, Sign},
    stale::Survey,
    viewer::Focus,
    worker::{Command, Home, LeftOut, LocalPhoto, News, Worker},
};

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Home,
    /// What the phone is connected to, and what it does with everything on it.
    Settings,
    Diagnostics,
    /// Everything that the mapper has changed on OpenStreetMap.
    Edits,
    /// One of those edits, by its number.
    Edit(i64),
    /// Its map on the whole screen.
    EditMap(i64),
    /// A map of the places around the mapper that nobody has changed for a while.
    Stale,
    /// What goes away if one of those is taken off the map. Only the mapper can say that it is gone.
    Removal,
    Photo {
        walk_id: String,
        ticket_id: String,
    },
    Map {
        ticket_id: String,
    },
    /// A photo on the whole screen, by its hash.
    Picture {
        sha256: String,
    },
}

/// The menus behind the buttons with three dots, and the one below the title of the home screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Lists,
    Drafts,
    /// How old the places on the map have to be.
    Ages,
    Photo,
    Edit,
}

/// Who publishes with this phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Me {
    /// For a moment after the start.
    Unknown,
    /// Nobody is connected to OpenStreetMap.
    Guest,
    /// By their name on OpenStreetMap. They may have to sign in again.
    In(String),
}

/// What the mapper has to confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Disconnecting OpenStreetMap.
    SignOut,
    /// Turning Pinhole AI off.
    Deactivate,
    /// Deleting all photos and places.
    DeleteAll,
    /// The first time on this phone, with the ticket, also of a place that is removed.
    Publish(String),
    /// With the ticket.
    Remove(String),
    /// All selected photos.
    RemoveSelected,
    /// Only says why photos were left out.
    LeftOut,
    /// Connecting a ChatGPT plan. True for another account than before.
    ConnectPlan(bool),
    DisconnectPlan,
    /// Says that the example, which is this ticket, is not published, and what publishing is.
    Example(String),
    /// Publishing this ticket needs an account.
    SignIn(String),
    /// Turning Pinhole AI on, which sends photos to our server.
    Activate,
    /// Only says that it does not work on this phone.
    NotAccepted,
    /// Getting a newer version of the app.
    Update,
    /// Which AI should read the photo of this ticket.
    Reader(String),
    /// Says why the photo of this ticket is not read for now, and what helps.
    Paused(String),
}

/// Until the app knows who it is.
const SIGNING_IN: &str = "Signing in…";

/// As under the icon on the home screen, which AndroidManifest.xml names.
pub const APP_NAME: &str = "Pinhole";

/// How long the mapper can take "Publish" back, in seconds. Until then, only this phone knows of it. If
/// the app is closed, it is sent after the next start.
pub(crate) const TIME_TO_UNDO: f64 = 5.0;
/// How long the bar stays afterwards. A tap that comes a little late must not hit what is below it.
const TOO_LATE: f64 = 1.0;

/// A photo that the mapper is done with a moment ago. It is sent when no time is left.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    /// Saved already, in case the app is closed.
    pub(crate) done: Decided,
    /// The ticket as it was.
    pub before: Ticket,
    /// Since when. Only [`State::poll`] knows the time.
    pub(crate) since: Option<f64>,
    /// How many seconds are left to take it back, rounded up.
    pub left: u32,
}

/// Of a place that the app does not know any more.
static NO_TAGS: Tags = Tags::new();

/// How long a step has to be on the screen before it can be answered, in seconds.
const MOMENT: f64 = 0.25;

/// How long a toast stays, such as the one with what has to be accepted before publishing, in seconds.
const TOLD: f64 = 3.0;

/// What the app says after a tap on the ID of the ChatGPT account.
pub const COPIED: &str = "Account ID copied";

/// A finger is never quite still.
pub const STILL: f32 = 8.0;
/// How fast a finger leaves for the map or the photo to glide on, in points per second.
const FLING: f32 = 150.0;
/// How far they glide, in seconds at the finger's speed.
const GLIDE: f32 = 0.16;

/// Size of the viewer, and the photo's width over its height.
pub type Viewer = ((f32, f32), f32);

/// The part of the photo that the photo screen shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    /// What the open step is about, or else where the facts are.
    #[default]
    Step,
    Whole,
    /// One fact, by its place in the list.
    Fact(usize),
}

pub struct State {
    pub me: Me,
    /// Whether this phone can edit in the mapper's name. Without this, nothing can be published.
    pub is_signed_in: bool,
    /// Whether Pinhole AI is on, and whether it is being turned on.
    pub has_pinhole: bool,
    pub is_activating: bool,
    /// The mapper's number on OpenStreetMap, in whose name they publish. Without one, it is 0.
    pub(crate) osm_id: i64,
    /// How much of Pinhole AI is left. None until the server has answered.
    pub device: Option<Device>,
    /// Their own ChatGPT plan.
    pub plan: chatgpt::View,
    /// Which AIs they use, and in which order.
    pub ai: Choice,
    /// Why that AI has not worked for longer than a moment.
    pub ai_trouble: Option<String>,
    pub ask: Option<Ask>,
    /// Whether someone on this phone has confirmed what publishing means.
    pub(crate) knows_publishing: bool,
    /// Whether Android stops the app soon after it leaves the screen.
    pub only_in_front: bool,
    /// Whether this phone may still offer to show the progress of photos in a notification.
    may_offer: bool,
    /// How old a place has to be to get a pin on the map of places to update.
    pub oldness: Age,
    /// Whether Android would ask the mapper about notifications.
    can_ask: bool,
    /// Whether the offer was on the panel for the photos that are on their way.
    has_offered: bool,
    /// Whether the server needs a newer app. Then this is shown instead of the pages.
    pub is_too_old: bool,
    /// A version of the app that is newer than this one, if there is one.
    pub newer: Option<String>,
    pub(crate) preview: crate::screens::diagnostics::Preview,
    pub(crate) diagnostic_handle: Option<AppHandle<State>>,
    pub pages: NavigationStackState<Page>,
    commands: Sender<Command>,
    /// Taken by the worker when the app starts.
    start: Option<(Receiver<Command>, AppHandle<State>)>,
    images: Option<ImageCache>,
    /// The small copy of the example, for its button.
    pub example: Option<Image>,
    /// By the photo's hash. Only the last ones that were near the screen.
    pub thumbnails: HashMap<String, Image>,
    /// The hashes of those, and of others that are on their way. The last one was seen last.
    pub(crate) recent: Vec<String>,
    /// The hashes of those that are on their way.
    pub(crate) asked: HashSet<String>,
    /// The last few photos on the photo screen, by hash.
    pub large: Vec<(String, Image)>,
    /// The photos that this phone has, on the screen or not.
    here: Here,
    /// The files of large photos, by hash. Android may delete them at any time.
    files: HashMap<String, PathBuf>,
    pub look: Look,
    /// Where the mapper moved the photo to, instead of what `look` shows. Until the next tap or step.
    pub by_hand: Option<Focus>,
    /// The photo when the finger touched it, and how far the finger was when it began to drag.
    grabbed_photo: Option<(Focus, Option<(f32, f32)>)>,
    /// The same as `by_hand` for the photo on the whole screen. Without it, all of the photo is visible.
    pub picture_by_hand: Option<Focus>,
    /// The details that the summary shows. None for all.
    pub only: Option<Fate>,
    /// Photos on their way.
    pub batch: Batch,
    /// The open list on the home screen.
    pub tab: Tab,
    /// The tickets of that list that the mapper has selected.
    pub selected: BTreeSet<String>,
    /// The open menu, if any.
    pub menu: Option<Menu>,
    /// The order in which the mapper checks the photos.
    order: Vec<String>,
    /// Decisions that are not carried out yet, oldest first. That takes a moment.
    pub(crate) unsent: Vec<Decided>,
    /// How many decisions there were, also before the app was closed.
    pub(crate) decided: u64,
    /// What the mapper was done with in the last few seconds, oldest first.
    pub held: Vec<Held>,
    /// What the mapper takes back. It shows once it is certain that it will not be sent, which takes
    /// a few milliseconds.
    pub(crate) undoing: Vec<Held>,
    /// Tickets that the mapper removed.
    removed: HashSet<String>,
    /// Tickets as they were when the mapper finished them, while their page slides away.
    leaving: HashMap<String, Ticket>,
    /// What only the screen knows about the ticket on it.
    draft: Draft,
    /// The step that the mapper opened. Otherwise, the list of all is shown.
    step: Option<String>,
    /// The ticket and the step on the screen, and since when.
    pub(crate) shown: ((String, Option<String>), Option<f64>),
    /// The last button in the list that was tapped, and when.
    ticked: Option<(String, f64)>,
    /// The step that has to be accepted before publishing, after a tap on "Publish", and until when the
    /// app points at it.
    missing: Option<(String, f64)>,
    /// Until when the app says that the ID of the ChatGPT account was copied.
    copied: Option<f64>,
    /// The keys of the changes that are being written, each with a line in `edits`.
    pub editing: Vec<String>,
    pub edits: [TextEdit; 3],
    pub filter: TextEdit,
    /// Everything around a ticket's photo.
    pub near: HashMap<String, Vec<Place>>,
    /// The houses there, if they are known.
    addresses: HashMap<String, Addresses>,
    pub map: View,
    /// The map when the finger touched it. None if this finger does not move the map.
    grabbed: Option<View>,
    /// The point between two fingers.
    pinched: Option<(f32, f32)>,
    /// Size of the map on the screen.
    pub map_size: (f32, f32),
    /// The text size that the map has room for.
    map_text: TextSize,
    pub tiles: HashMap<TileId, Image>,
    /// The same without their colours, for behind the place of a photo.
    pub quiet_tiles: HashMap<TileId, Image>,
    /// Size of the block with the place on the screen.
    pub card_size: (f32, f32),
    /// What the worker was asked for behind it, unless another map asked for something since.
    pub card_asked: Vec<Piece>,
    pub walks: Vec<Walk>,
    /// Whether the app knows what is on this phone.
    pub knows_walks: bool,
    pub details: HashMap<String, WalkDetail>,
    pub log: Log,
    pub survey: Survey,
    /// The place on the page about removing it, also while that page slides away.
    pub removing: Option<Removing>,
    /// Places on their way off the map, as tickets without a photo.
    pub(crate) removals: Vec<Ticket>,
    pub local: Vec<LocalPhoto>,
    /// Photos picked a moment ago that the worker is still copying, by walk.
    pub picked: HashMap<String, usize>,
    pub offline: Option<String>,
    /// Whether the reason is shown too.
    pub offline_details: bool,
    pub notice: Option<String>,
    /// Photos of this batch without a location, until the mapper has read why.
    pub left_out: LeftOut,
}

impl State {
    pub fn new(handle: AppHandle<State>) -> Self {
        let (commands, receiver) = channel();
        Self {
            diagnostic_handle: Some(handle.clone()),
            start: Some((receiver, handle)),
            ..Self::empty(commands)
        }
    }

    fn empty(commands: Sender<Command>) -> Self {
        Self {
            me: Me::Unknown,
            is_signed_in: false,
            has_pinhole: false,
            is_activating: false,
            osm_id: GUEST,
            device: None,
            plan: chatgpt::View::default(),
            ai: Choice::default(),
            ai_trouble: None,
            ask: None,
            knows_publishing: false,
            is_too_old: false,
            newer: None,
            preview: Default::default(),
            diagnostic_handle: None,
            pages: NavigationStackState::new(Page::Home),
            commands,
            start: None,
            images: None,
            example: None,
            thumbnails: HashMap::new(),
            recent: Vec::new(),
            asked: HashSet::new(),
            large: Vec::new(),
            here: Here::default(),
            files: HashMap::new(),
            look: Look::default(),
            by_hand: None,
            grabbed_photo: None,
            picture_by_hand: None,
            only: None,
            batch: Batch::default(),
            tab: Tab::default(),
            selected: BTreeSet::new(),
            menu: None,
            held: Vec::new(),
            removed: HashSet::new(),
            leaving: HashMap::new(),
            order: Vec::new(),
            unsent: Vec::new(),
            decided: 0,
            undoing: Vec::new(),
            draft: Draft::default(),
            step: None,
            shown: (Default::default(), None),
            ticked: None,
            missing: None,
            copied: None,
            editing: Vec::new(),
            edits: Default::default(),
            filter: TextEdit::default(),
            near: HashMap::new(),
            addresses: HashMap::new(),
            map: View::default(),
            grabbed: None,
            pinched: None,
            map_size: (0.0, 0.0),
            map_text: TextSize::NORMAL,
            tiles: HashMap::new(),
            quiet_tiles: HashMap::new(),
            card_size: (0.0, 0.0),
            card_asked: Vec::new(),
            walks: Vec::new(),
            knows_walks: false,
            details: HashMap::new(),
            log: Log::default(),
            survey: Survey::default(),
            removing: None,
            removals: Vec::new(),
            local: Vec::new(),
            picked: HashMap::new(),
            offline: None,
            only_in_front: false,
            may_offer: false,
            oldness: Age::Months,
            can_ask: false,
            has_offered: false,
            offline_details: false,
            notice: None,
            left_out: LeftOut::default(),
        }
    }

    pub fn send(&self, command: Command) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "fails only while the app is closing"
        )]
        let _ = self.commands.send(command);
    }

    /// All photos and places are deleted. What the phone is connected to stays, and so does the page.
    fn start_over(&mut self) {
        let empty = Self::empty(self.commands.clone());
        let old = std::mem::replace(self, empty);
        *self = Self {
            me: old.me,
            is_signed_in: old.is_signed_in,
            has_pinhole: old.has_pinhole,
            is_activating: old.is_activating,
            osm_id: old.osm_id,
            device: old.device,
            plan: old.plan,
            ai: old.ai,
            ai_trouble: old.ai_trouble,
            pages: old.pages,
            images: old.images,
            example: old.example,
            start: old.start,
            diagnostic_handle: old.diagnostic_handle,
            preview: old.preview,
            is_too_old: old.is_too_old,
            newer: old.newer,
            knows_publishing: old.knows_publishing,
            only_in_front: old.only_in_front,
            may_offer: old.may_offer,
            oldness: old.oldness,
            can_ask: old.can_ask,
            offline: old.offline,
            edits: old.edits,
            // The next decision is still a later one.
            decided: old.decided,
            notice: Some("All photos and places are deleted".into()),
            ..Self::empty(self.commands.clone())
        };
    }

    /// Opens OpenStreetMap's page, to publish. Afterwards, the app is where it was, or at this ticket if Android has closed
    /// it in between.
    pub fn sign_in(&mut self, ticket_id: Option<String>) {
        self.notice = None;
        self.send(Command::SignIn(ticket_id));
    }

    /// The browser opened the app.
    fn returned(&mut self, link: &str) {
        // It only had to come to the front. The browser has told the rest to `chatgpt::sign_in`.
        if link.starts_with(chatgpt::sign_in::BACK) {
            return;
        }
        self.notice = Some(SIGNING_IN.into());
        self.send(Command::Return(link.to_owned()));
    }

    /// Opens a page in the browser, which slides in over the app on Android. Its address can be a secret.
    pub fn browse(&mut self, address: &str, tx: &mut Tx) {
        let opened = tx.open_url_redacted_then(address, |s: &mut Self, result, _| {
            if result.is_err() {
                s.notice = Some("No browser could be opened".into());
            }
        });
        if opened.is_err() {
            self.notice = Some("This page cannot be opened".into());
        }
    }

    /// Copies the whole ID of the ChatGPT account, of which the screen may only show the ends.
    pub fn copy_account_id(&mut self, tx: &mut Tx) {
        let Some(plan) = &self.plan.plan else { return };
        tx.copy_then(plan.account_id.clone(), |s: &mut Self, result, tx| {
            match result {
                Ok(()) => {
                    let until = tx.clock() + TOLD;
                    s.copied = Some(until);
                    tx.wake_at(until);
                    tx.announce(COPIED, LiveRegion::Polite);
                }
                // Something else was copied right after it, which says so itself.
                Err(CopyError::Superseded) => {}
                Err(_) => s.notice = Some("The account ID could not be copied".into()),
            }
        });
    }

    /// Whether the ID of the ChatGPT account was copied a moment ago.
    pub fn has_copied(&self) -> bool {
        self.copied.is_some()
    }

    pub fn open_settings(&mut self, tx: &mut Tx) {
        if *self.pages.top() == Page::Home {
            self.notice = None;
            self.selected.clear();
            NavigationStack::push(&mut self.pages, Page::Settings, tx);
        }
    }

    /// Photos that have no ticket yet.
    pub fn new_photos(&self) -> usize {
        self.local.len() + self.copying()
    }

    /// Photos for which this phone still has something to do.
    pub fn unread_photos(&self) -> usize {
        let stages = self.stages();
        let left = stages.iter().filter(|(_, stage)| stage.is_pending());
        left.count() + self.copying()
    }

    /// How many places wait until the mapper signs in.
    pub fn needs_sign_in(&self) -> usize {
        let is_it = |ticket: &&Ticket| {
            ticket.state == TicketState::Ready
                && ticket.problem.as_deref() == Some(words::NOT_CONNECTED)
        };
        self.published_tickets().filter(is_it).count()
    }

    /// How many wait until somebody else signs in, who has published them.
    pub fn waits_for_others(&self) -> usize {
        let is_it = |ticket: &&Ticket| {
            let problem = ticket.problem.as_deref();
            ticket.state == TicketState::Ready && problem.is_some_and(words::is_other_account)
        };
        self.published_tickets().filter(is_it).count()
    }

    /// How many places are on their way to the map in the mapper's name.
    pub fn on_their_way(&self) -> usize {
        self.not_sent() - self.waits_for_others()
    }

    /// How many places the mapper is done with that are not on the map yet.
    pub fn not_sent(&self) -> usize {
        let is_ready = |ticket: &&Ticket| ticket.state == TicketState::Ready;
        self.published_tickets().filter(is_ready).count()
    }

    /// With those that have no photo.
    fn published_tickets(&self) -> impl Iterator<Item = &Ticket> {
        self.all_tickets()
            .chain(self.tickets(WITHOUT_PHOTO))
            .chain(&self.removals)
    }

    /// Asks before something happens. The second half of a double tap is no answer to the question that
    /// it opened, so from now on, that is what has to be seen.
    pub fn ask(&mut self, ask: Ask) {
        self.ask = Some(ask);
        self.shown.1 = None;
    }

    /// The answer is no.
    pub fn decline(&mut self, tx: &mut Tx) {
        if self.has_been_seen(tx) && self.ask.take() == Some(Ask::Update) {
            self.send(Command::EndUpdate);
        }
    }

    /// To where this app came from, which has the newer one. `PinholeActivity` opens Obtainium instead of the page if
    /// that has installed this app.
    pub fn get_update(&mut self, tx: &mut Tx) {
        self.browse(&server::download_page(), tx);
    }

    /// Offers a newer version, unless the mapper is doing something.
    fn offer_update(&mut self) {
        let is_idle = self.ask.is_none() && self.menu.is_none() && !self.is_selecting();
        if is_idle && *self.pages.top() == Page::Home {
            self.ask(Ask::Update);
        }
    }

    pub fn confirm(&mut self, ask: &Ask, tx: &mut Tx) {
        if !self.has_been_seen(tx) {
            return;
        }
        self.ask = None;
        self.notice = None;
        match ask {
            Ask::SignOut => {
                self.release();
                self.send(Command::SignOut);
            }
            Ask::Deactivate => self.send(Command::Deactivate),
            Ask::DeleteAll => self.send(Command::DeleteAll),
            Ask::Publish(ticket_id) => {
                self.knows_publishing = true;
                self.send(Command::KnowsPublishing);
                if self.can_remove_place(ticket_id) {
                    self.finish_removal(tx);
                } else {
                    self.finish(ticket_id, Act::Done, tx);
                }
            }
            Ask::Example(ticket_id) => self.finish_example(ticket_id, tx),
            Ask::Remove(ticket_id) => self.finish(ticket_id, Act::Remove, tx),
            Ask::RemoveSelected => self.put_selected_away(&Act::Remove),
            // Whoever has read it needs no line about it any more.
            Ask::LeftOut => self.left_out = LeftOut::default(),
            Ask::ConnectPlan(another) => self.send(Command::ConnectPlan { another: *another }),
            Ask::DisconnectPlan => self.send(Command::DisconnectPlan),
            Ask::SignIn(ticket_id) => self.sign_in(Some(ticket_id.clone())),
            Ask::Activate => {
                self.is_activating = true;
                self.send(Command::Activate);
            }
            Ask::NotAccepted => self.ask(Ask::ConnectPlan(false)),
            Ask::Update => {
                self.send(Command::EndUpdate);
                self.get_update(tx);
            }
            Ask::Reader(ticket_id) => self.read_with(Ai::ChatGpt, ticket_id),
            Ask::Paused(ticket_id) => self.leave_pause(Some(ticket_id)),
        }
    }

    /// Photos picked a moment ago that the worker is still copying.
    pub fn copying(&self) -> usize {
        self.picked.values().sum()
    }

    /// Takes in news from the worker.
    fn hear(&mut self, news: News, tx: &mut Tx) {
        let blurred = self.blurred_photo();
        let sign = self.open_sign();
        match news {
            News::Browse(address) => return self.browse(&address, tx),
            News::TakenBack(id) => self.taken_back(&id, tx),
            News::GoOn(id) => self.go_on_with(id, tx),
            News::Editing(id) => {
                if *self.pages.top() == Page::Stale
                    && let Some(place) = self.survey.chosen
                    && self
                        .map_edit(place)
                        .is_some_and(|ticket| ticket.id == id && to_check(ticket))
                {
                    self.show_photo(WITHOUT_PHOTO.into(), id, tx);
                }
            }
            news => self.apply(news),
        }
        // The mapper has added it here as well.
        if let Some(sha256) = blurred.filter(|sha256| self.has_sharp(sha256)) {
            self.enlarge_picture(sha256);
        }
        self.track();
        self.follow();
        if *self.pages.top() == Page::Home {
            // Rows move to their new places instead of jumping there.
            tx.animated();
        }
        let now = self.open_sign();
        if sign != now {
            // It grows and shrinks.
            tx.animated();
            if let Some(now) = now {
                tx.announce(now.words(), LiveRegion::Polite);
            }
        }
    }

    /// The AI that does everything now, if there is one.
    pub fn used_ai(&self) -> Option<Ai> {
        self.ai.used(self.has_pinhole, self.plan.plan.is_some())
    }

    /// Lets an AI read a photo that the mapper has begun to check by hand. Without one, they choose first. If it
    /// cannot go on, this says why.
    pub fn read_sign(&mut self, ticket_id: &str, tx: &mut Tx) {
        let sign = self.any_ticket(ticket_id).and_then(|it| self.sign(it));
        if matches!(sign, Some(Sign::Paused(_))) {
            if self.has_been_seen(tx) {
                self.ask(Ask::Paused(ticket_id.to_owned()));
            }
        } else if self.used_ai().is_some() {
            self.send(Command::Read(ticket_id.to_owned()));
        } else if self.has_been_seen(tx) {
            self.ask(Ask::Reader(ticket_id.to_owned()));
        }
    }

    /// The mapper chose an AI for a photo, which it reads as soon as it can. All others that nobody has touched
    /// follow.
    pub fn read_with(&mut self, ai: Ai, ticket_id: &str) {
        self.ask = None;
        self.send(Command::Read(ticket_id.to_owned()));
        match ai {
            // What each of them means is a question of its own.
            Ai::ChatGpt => self.ask(Ask::ConnectPlan(false)),
            Ai::Pinhole => self.ask(Ask::Activate),
        }
    }

    /// Does what helps against a pause. If it was about one photo, that one is then read first.
    pub fn leave_pause(&mut self, ticket_id: Option<&str>) {
        let Some(pause) = self.pause() else { return };
        if let Some(id) = ticket_id {
            self.send(Command::Read(id.to_owned()));
        }
        match pause {
            Pause::UsedUp if self.plan.plan.is_some() => {
                self.choose_ai(Choice { first: Ai::ChatGpt });
            }
            Pause::UsedUp | Pause::Plan(Stop::Ended) => self.ask(Ask::ConnectPlan(false)),
            Pause::Plan(Stop::NotAllowed | Stop::Unsupported) => {
                self.send(Command::TryPlanAgain);
            }
            Pause::Plan(Stop::Limit { .. }) | Pause::Trouble(_) => {}
        }
    }

    /// The mapper knows why nothing is read for now, so the panel makes room.
    pub fn accept_pause(&mut self, tx: &mut Tx) {
        self.batch.accepted = self.pause();
        self.end_batch();
        tx.animated();
    }

    /// Shows a choice at once. The worker saves it.
    pub fn choose_ai(&mut self, choice: Choice) {
        self.ai = choice;
        self.send(Command::ChooseAi(choice));
    }

    /// Every photo and how far it has come, in the order they were taken.
    pub fn stages(&self) -> Vec<(Cell, Stage)> {
        let photos = self.all_tickets().flat_map(|ticket| &ticket.photos);
        let cells = cells(photos, &self.local);
        batch::stages(cells, self.all_tickets(), |it| self.can_read(it))
    }

    /// Follows the photos on their way.
    fn track(&mut self) {
        let (stages, copying) = (self.stages(), self.copying());
        let pause = self.pause();
        self.batch.update(&stages, copying, pause.as_ref());
        // Whoever leaves it alone until their photos are ready does not want it.
        if !self.batch.is_done {
            let view = self.batch.view(&stages, copying);
            self.has_offered |= self.has_batch() && new_photos::offers(self, &view);
        } else if self.has_offered {
            self.end_offer();
        }
    }

    /// Whether the panel may offer to show the progress in a notification. Before Android 14 there is
    /// none, because nothing goes on in the background.
    pub fn may_offer(&self) -> bool {
        let can_be_shown = self.can_ask && !self.only_in_front && !self.is_only_example();
        self.may_offer && can_be_shown && !self.batch.is_done
    }

    /// The offer is over, whatever the mapper said.
    fn end_offer(&mut self) {
        self.has_offered = false;
        if std::mem::take(&mut self.may_offer) {
            self.send(Command::EndOffer);
        }
    }

    pub fn decline_offer(&mut self, tx: &mut Tx) {
        self.end_offer();
        tx.animated();
    }

    /// Now Android asks as well. If the answer is no there, that counts too.
    pub fn accept_offer(&mut self, tx: &mut Tx) {
        self.decline_offer(tx);
        notifications::ask();
    }

    fn add(&mut self, photos: Vec<FileHandle>) {
        let walk_id = new_id();
        self.notice = None;
        self.left_out = LeftOut::default();
        self.menu = None;
        self.tab = Tab::Inbox;
        self.picked.insert(walk_id.clone(), photos.len());
        self.send(Command::Add { walk_id, photos });
        self.track();
    }

    /// Shows what the app does with a photo, without an AI or an account.
    pub fn add_example(&mut self) {
        if self.has_example() {
            return;
        }
        self.notice = None;
        self.tab = Tab::Inbox;
        self.picked.insert(EXAMPLE.into(), 1);
        self.send(Command::AddExample);
        self.track();
    }

    /// Whether there is something to say about photos on their way.
    pub fn has_batch(&self) -> bool {
        !self.batch.is_empty() || self.copying() > 0 || self.left_out.photos > 0
    }

    /// Whether all photos of a batch are ready or left out, and only that is left to say.
    pub fn is_batch_finished(&self) -> bool {
        self.batch.is_done
            || (self.batch.is_empty() && self.copying() == 0 && self.left_out.photos > 0)
    }

    fn end_batch(&mut self) {
        self.batch = self.batch.next();
        self.left_out = LeftOut::default();
    }

    /// The mapper has seen that their photos are ready.
    pub fn hide_good_news(&mut self, tx: &mut Tx) {
        if self.is_batch_finished() {
            self.end_batch();
            tx.animated();
        }
    }

    pub fn open_photo(&mut self, ticket_id: String, tx: &mut Tx) {
        if *self.pages.top() != Page::Home {
            return;
        }
        let Some(walk_id) = self.walk_of(&ticket_id) else {
            return;
        };
        let inbox = self.sorted_tickets().into_iter();
        let inbox = inbox.filter(|ticket| Tab::of(ticket) == Tab::Inbox);
        self.order = inbox.map(|ticket| ticket.id.clone()).collect();
        self.show_photo(walk_id, ticket_id, tx);
    }

    fn walk_of(&self, ticket_id: &str) -> Option<String> {
        let has = |detail: &&WalkDetail| detail.tickets.iter().any(|t| t.id == ticket_id);
        Some(self.details.values().find(has)?.walk.id.clone())
    }

    pub fn show_photo(&mut self, walk_id: String, ticket_id: String, tx: &mut Tx) {
        self.menu = None;
        self.selected.clear();
        // The photo of an edit can be on another phone.
        if self.ticket(&walk_id, &ticket_id).is_none() && !self.is_from_edit() {
            return;
        }
        self.want_thumbnail_of(&ticket_id);
        self.enlarge(&walk_id, &ticket_id);
        self.forget_inputs();
        NavigationStack::push(&mut self.pages, Page::Photo { walk_id, ticket_id }, tx);
        self.follow();
    }

    /// Fetches the large copy of a photo, if the phone knows the photo.
    fn enlarge(&self, walk_id: &str, ticket_id: &str) {
        let Some(ticket) = self.ticket(walk_id, ticket_id) else {
            return;
        };
        // The following one is fetched already, because it is probably next.
        let after = self.after(ticket_id);
        let after = after.filter(|_| !self.is_from_edit());
        let photos: Vec<_> = [Some(ticket), after]
            .into_iter()
            .flatten()
            .filter_map(|ticket| ticket.photos.first())
            .map(|photo| photo.sha256.clone())
            .collect();
        for sha256 in photos {
            self.enlarge_picture(sha256);
        }
    }

    /// The same for any photo.
    fn enlarge_picture(&self, sha256: String) {
        if !self.large.iter().any(|(known, _)| *known == sha256) {
            self.send(Command::Enlarge(sha256));
        }
    }

    /// What is known about a photo.
    pub fn photo(&self, sha256: &str) -> Option<&Photo> {
        let mut photos = self.all_tickets().flat_map(|ticket| &ticket.photos);
        photos.find(|photo| photo.sha256 == sha256)
    }

    /// Shows a photo on the whole screen.
    pub fn open_picture(&mut self, sha256: String, tx: &mut Tx) {
        // A second tap while the page slides in must not open it twice.
        if !matches!(self.pages.top(), Page::Photo { .. }) {
            return;
        }
        // The keyboard would cover the photo. What was written stays.
        tx.blur();
        self.menu = None;
        self.grabbed_photo = None;
        self.picture_by_hand = None;
        self.enlarge_picture(sha256.clone());
        NavigationStack::push(&mut self.pages, Page::Picture { sha256 }, tx);
    }

    /// The page on the screen, or the one below a photo on the whole screen, which goes on as if it were
    /// visible, so that nothing on it has changed when the mapper returns.
    pub fn page(&self) -> &Page {
        let mut pages = self.pages.entries().iter().rev();
        let page = pages.find(|page| !matches!(page, Page::Picture { .. }));
        page.unwrap_or_else(|| self.pages.top())
    }

    /// The photo on the screen, if this phone has no copy in which small letters can be read.
    fn blurred_photo(&self) -> Option<String> {
        let sha256 = match self.pages.top() {
            Page::Picture { sha256 } => sha256,
            Page::Photo { ticket_id, .. } => &self.any_ticket(ticket_id)?.photos.first()?.sha256,
            _ => return None,
        };
        (!self.has_sharp(sha256)).then(|| sha256.clone())
    }

    fn forget_inputs(&mut self) {
        self.draft = Draft::default();
        self.step = None;
        self.leave_step();
    }

    /// Whether the mapper is writing something about a photo.
    fn is_writing(&self) -> bool {
        self.filter.focused
            || !self.editing.is_empty() && self.edits.iter().any(|edit| edit.focused)
    }

    fn leave_step(&mut self) {
        self.editing.clear();
        self.filter = TextEdit::default();
        self.look_at(Look::default());
        self.only = None;
    }

    /// Shows a part of the photo, wherever the mapper moved it before.
    pub fn look_at(&mut self, look: Look) {
        self.look = look;
        self.by_hand = None;
        self.grabbed_photo = None;
    }

    /// A tap on the photo: between what the step is about and the whole photo. If the mapper moved
    /// the photo, back to what it showed by itself.
    pub fn tap_photo(&mut self) {
        self.look_at(match (self.look, self.by_hand) {
            (Look::Fact(n), Some(_)) => Look::Fact(n),
            (Look::Step, None) => Look::Whole,
            _ => Look::Step,
        });
    }

    /// Where the mapper moved the photo to that they see.
    fn hand(&mut self) -> &mut Option<Focus> {
        if matches!(self.pages.top(), Page::Picture { .. }) {
            &mut self.picture_by_hand
        } else {
            &mut self.by_hand
        }
    }

    /// One finger on the photo. `shown` is what it shows by itself. Taps are not handled here.
    pub fn drag_photo(&mut self, viewer: Viewer, shown: Focus, drag: &Drag, tx: &mut Tx) {
        let (size, shape) = viewer;
        let now = self.hand().unwrap_or(shown);
        match drag.phase {
            Phase::Down => self.grabbed_photo = Some((now, None)),
            Phase::Move => {
                let Some((grabbed, start)) = &mut self.grabbed_photo else {
                    return;
                };
                if start.is_none() && drag.dx.hypot(drag.dy) < STILL {
                    return;
                }
                // From here on, so that the photo does not jump to the finger.
                let (x, y) = *start.get_or_insert((drag.dx, drag.dy));
                let by = (drag.dx - x, drag.dy - y);
                let moved = grabbed.moved(size, shape, by, 1.0, (0.0, 0.0));
                *self.hand() = Some(moved);
            }
            Phase::Up => {
                let grabbed = self.grabbed_photo.take();
                let has_moved = grabbed.is_some_and(|(_, start)| start.is_some());
                let [vx, vy] = drag.velocity;
                if has_moved && !drag.cancelled && vx.hypot(vy) > FLING {
                    let by = (vx * GLIDE, vy * GLIDE);
                    *self.hand() = Some(now.moved(size, shape, by, 1.0, (0.0, 0.0)));
                    tx.motion(Spring::new(0.6, 0.0));
                }
            }
        }
    }

    /// Two fingers on the photo: `at` is the point between them, and None when they leave.
    pub fn pinch_photo(
        &mut self,
        (size, shape): Viewer,
        shown: Focus,
        at: Option<(f32, f32)>,
        delta: f32,
    ) {
        // The finger that came first does not drag the photo any more.
        self.grabbed_photo = None;
        let before = std::mem::replace(&mut self.pinched, at);
        let Some(at) = at else { return };
        let by = before.map_or((0.0, 0.0), |before| (at.0 - before.0, at.1 - before.1));
        let now = self.hand().unwrap_or(shown);
        *self.hand() = Some(now.moved(size, shape, by, (1.0 + delta).max(0.1), at));
    }

    /// The step that has the screen for itself: the one that the mapper opened, or the question which
    /// place it is, as nothing can be compared before that. None for the list.
    pub fn current_step(&self, ticket: &Ticket) -> Option<Step> {
        if !to_check(ticket) {
            return None;
        }
        // Something that nothing was suggested for.
        let written = self
            .step
            .as_deref()
            .and_then(|step| review::by_hand(ticket, step));
        if written.is_some() {
            return written;
        }
        let mut steps = review::steps(ticket, &self.draft(&ticket.id));
        let opened = steps.iter().position(|step| {
            Some(&step.id) == self.step.as_ref() && step.progress != Progress::Later
        });
        let place = || {
            steps
                .iter()
                .position(|step| step.ask == review::Ask::Place && step.progress == Progress::Open)
        };
        opened.or_else(place).map(|n| steps.swap_remove(n))
    }

    /// Whether the mapper opened a step, so that going back leads to the list.
    pub fn is_inside(&self, ticket: &Ticket) -> bool {
        self.is_open(&ticket.id)
            && self.step.is_some()
            && self.current_step(ticket).map(|step| step.id) == self.step
    }

    /// Remembers since when a new step is on the screen, and gets the map ready.
    fn follow(&mut self) {
        self.tidy_selection();
        // News can take away what the question is about.
        let is_over = match &self.ask {
            Some(Ask::Publish(id) | Ask::SignIn(id)) => {
                !self.can_publish(id) && !self.can_remove_place(id)
            }
            Some(Ask::Example(id)) => !self.can_publish(id),
            Some(Ask::Reader(id)) => !self.is_open(id),
            Some(Ask::Paused(id)) => !self.is_open(id) || self.pause().is_none(),
            Some(Ask::Remove(id)) => !self.can_remove(id),
            Some(Ask::RemoveSelected) => !self.is_selecting(),
            Some(Ask::LeftOut) => self.left_out.photos == 0,
            // Someone who comes back from signing in goes on with a photo.
            Some(Ask::Update) => *self.pages.top() != Page::Home,
            Some(
                Ask::SignOut
                | Ask::Deactivate
                | Ask::DeleteAll
                | Ask::ConnectPlan(_)
                | Ask::DisconnectPlan
                | Ask::Activate
                | Ask::NotAccepted,
            )
            | None => false,
        };
        if is_over {
            self.ask = None;
        }
        let Page::Photo { ticket_id, .. } = self.page() else {
            return;
        };
        let step = self
            .any_ticket(ticket_id)
            .and_then(|ticket| self.current_step(ticket));
        let is_place = step
            .as_ref()
            .is_some_and(|step| step.ask == review::Ask::Place);
        let now = (ticket_id.clone(), step.map(|step| step.id));
        let is_new = self.shown.0 != now;
        if is_place && (is_new || self.draft.ticket_id != now.0) {
            self.begin_place(&now.0);
        }
        if is_new {
            self.shown = (now, None);
            self.missing = None;
            self.by_hand = None;
            self.grabbed_photo = None;
        }
        self.fetch_card_tiles();
    }

    /// False for a moment after a step or a question appeared, so that tapping twice cannot accept something
    /// that nobody has seen.
    pub(crate) fn has_been_seen(&self, tx: &Tx) -> bool {
        let since = self.shown.1;
        since.is_some_and(|since| tx.clock() - since >= MOMENT)
    }

    pub fn open_step(&mut self, step: &str, tx: &mut Tx) {
        // The second half of a double tap on the button before it.
        if !self.has_been_seen(tx) {
            return;
        }
        self.leave_step();
        self.draft.all_kinds = false;
        self.step = Some(step.to_owned());
        self.follow();
    }

    /// Opens a line for a detail that nothing was suggested for, with what the map says.
    pub fn open_writing(&mut self, ticket_id: &str, key: &str, tx: &mut Tx) {
        if !self.has_been_seen(tx) {
            return;
        }
        let step = format!("{}{key}", review::WRITE);
        let step = self
            .any_ticket(ticket_id)
            .and_then(|ticket| review::by_hand(ticket, &step));
        let Some(step) = step else { return };
        self.open_step(&step.id, tx);
        self.start_editing(&step, tx);
    }

    /// Nothing changes. There is nothing else to see about a detail that only the mapper writes.
    pub fn stop_editing(&mut self, tx: &mut Tx) {
        self.editing.clear();
        if self
            .step
            .as_ref()
            .is_some_and(|step| step.starts_with(review::WRITE))
        {
            self.go_on(tx);
        }
    }

    /// Goes back to the list, with the row that was open in view.
    pub fn go_on(&mut self, tx: &mut Tx) {
        self.leave_step();
        self.draft.all_kinds = false;
        let left = self.step.take();
        self.follow();
        let Page::Photo { ticket_id, .. } = self.pages.top() else {
            return;
        };
        if let Some(key) = left.and_then(|step| self.row_of(ticket_id, |known| known.id == step)) {
            let list = format!("area-{ticket_id}-all");
            tx.scroll_center_unless_visible_in_instant(list, key);
        }
    }

    /// The key of the first row whose step `fits`.
    fn row_of(&self, ticket_id: &str, fits: impl Fn(&Step) -> bool) -> Option<String> {
        let all = lines(self.any_ticket(ticket_id)?);
        let row = all
            .iter()
            .find(|line| line.step.as_ref().is_some_and(&fits));
        row.map(Line::key)
    }

    /// Shows the first change that has to be accepted before the photo can be published, and says so.
    pub fn show_open(&mut self, ticket_id: &str, tx: &mut Tx) {
        let Some(ticket) = self.any_ticket(ticket_id) else {
            return;
        };
        let all = lines(ticket);
        let mut rows = all
            .iter()
            .filter_map(|line| Some((line, line.step.as_ref()?)));
        let Some((line, step)) = rows.find(|(_, step)| step.progress == Progress::Open) else {
            return;
        };
        let words = review::to_accept(review::open_steps(ticket, &self.draft(ticket_id)));
        let until = tx.clock() + TOLD;
        tx.scroll_center_unless_visible_in(format!("area-{ticket_id}-all"), line.key());
        tx.haptic(Haptic::Notify(HapticOutcome::Error));
        tx.announce(words, LiveRegion::Polite);
        tx.wake_at(until);
        self.missing = Some((step.id.clone(), until));
    }

    /// The step that the app points at because it has to be accepted before publishing.
    pub fn missing(&self) -> Option<&str> {
        self.missing.as_ref().map(|(step, _)| step.as_str())
    }

    /// The button of a row in the list: accepts what the row says, or takes that back.
    pub fn tick(&mut self, ticket_id: &str, step: &str, tx: &mut Tx) {
        self.missing = None;
        let now = tx.clock();
        // The second half of a double tap would take it back.
        let is_twice = self
            .ticked
            .as_ref()
            .is_some_and(|(last, at)| last == step && now - at < MOMENT);
        if is_twice || !self.has_been_seen(tx) {
            return;
        }
        let draft = self.draft(ticket_id);
        let Some(ticket) = self.any_ticket(ticket_id).filter(|_| draft.sent.is_none()) else {
            return;
        };
        let known = review::steps(ticket, &draft);
        let Some(known) = known.into_iter().find(|known| known.id == step) else {
            return;
        };
        if known.is_accepted() {
            for change in &known.changes {
                // With its value, or the server forgets what the mapper wrote.
                let (key, value) = (std::slice::from_ref(&change.key), change.value.as_deref());
                self.decide(ticket_id, key, Decision::Pending, value);
            }
        } else if known.can_accept() {
            self.decide(ticket_id, &known.keys(), Decision::Accepted, None);
        } else {
            return self.open_step(step, tx);
        }
        self.ticked = Some((step.to_owned(), now));
    }

    /// The photo to check after this one.
    pub fn after(&self, ticket_id: &str) -> Option<&Ticket> {
        review::next(&self.sorted_tickets(), &self.order, Some(ticket_id))
    }

    pub fn has_sharp(&self, sha256: &str) -> bool {
        self.here.sharp.contains(sha256)
    }

    /// Whether there is anything to show of a photo. One from before can be on another phone.
    pub fn has_picture(&self, photo: &Photo) -> bool {
        self.here.any.contains(&photo.sha256)
    }

    /// Whether this phone can read a photo.
    pub fn can_read(&self, ticket: &Ticket) -> bool {
        let mut photos = ticket.photos.iter();
        photos.all(|photo| self.has_sharp(&photo.sha256))
    }

    /// Whether a photo is not read, and cannot be read here, because it is not on this phone.
    pub fn is_elsewhere(&self, ticket: &Ticket) -> bool {
        batch::stage(Some(ticket), |ticket| self.can_read(ticket)) == Stage::Elsewhere
    }

    /// Opens the photo that is to be checked next, or goes back to the list after the last one.
    pub fn next_photo(&mut self, tx: &mut Tx) {
        let Page::Photo { ticket_id, .. } = self.pages.top().clone() else {
            return;
        };
        let next = self.after(&ticket_id).map(|ticket| ticket.id.clone());
        // It can be from another walk.
        match next.and_then(|id| Some((self.walk_of(&id)?, id))) {
            Some((walk_id, ticket_id)) => self.show_photo(walk_id, ticket_id, tx),
            None => self.back(tx),
        }
    }

    /// Ends what lasts for some time only. True if something changed.
    ///
    /// Only this knows the time. News from the worker comes with the clock of the last frame,
    /// which may be long ago.
    fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        let changed = self.pages.poll(now);
        self.tidy_pages();
        self.shown.1.get_or_insert(now);
        let is_over = self.is_batch_finished() && self.is_batch_over(now, tx);
        if is_over {
            self.end_batch();
        }
        let counted = self.count_down(now, tx);
        let told = self.missing.take_if(|(_, until)| now >= *until).is_some();
        if let Some((_, until)) = &self.missing {
            tx.wake_at(*until);
        }
        let copied = self.copied.take_if(|until| now >= *until).is_some();
        if let Some(until) = self.copied {
            tx.wake_at(until);
        }
        changed || counted || told || copied || is_over
    }

    /// Whether the good news about photos was on the screen for long enough.
    fn is_batch_over(&mut self, now: f64, tx: &mut Tx) -> bool {
        // Nobody sees it behind these, so it gets its time afterwards.
        if self.is_selecting() || self.ask == Some(Ask::LeftOut) {
            self.batch.shown_at = None;
            return false;
        }
        let long = if self.left_out.photos > 0 {
            batch::MIXED_NEWS
        } else {
            batch::GOOD_NEWS
        };
        let left = *self.batch.shown_at.get_or_insert(now) + long - now;
        if left > 0.0 {
            tx.wake_after(Duration::from_secs_f64(left));
        }
        left <= 0.0
    }

    /// Tells the server what the mapper did not take back in time. True if a second has passed.
    fn count_down(&mut self, now: f64, tx: &mut Tx) -> bool {
        let (mut changed, mut over) = (false, Vec::new());
        self.held.retain_mut(|held| {
            let left = *held.since.get_or_insert(now) + TIME_TO_UNDO - now;
            let seconds = left.ceil().max(0.0) as u32;
            changed |= seconds != held.left;
            if seconds == 0 && held.left > 0 {
                over.push(held.done.clone());
            }
            held.left = seconds;
            // Until the number changes, or the bar leaves.
            let next = if seconds > 0 {
                left - f64::from(seconds - 1)
            } else {
                left + TOO_LATE
            };
            changed |= next <= 0.0;
            if next > 0.0 {
                tx.wake_after(Duration::from_secs_f64(next));
            }
            next > 0.0
        });
        for done in over {
            self.release_one(done);
        }
        changed
    }

    /// Tells the server at once, because nobody can take it back while the app is not on the screen.
    fn release(&mut self) {
        for held in std::mem::take(&mut self.held) {
            if held.left > 0 {
                self.release_one(held.done);
            }
        }
    }

    fn release_one(&mut self, done: Decided) {
        self.unsent.push(done.clone());
        self.send(Command::Release(done));
    }

    /// Whether the server does not know yet that the mapper is done with this ticket.
    fn is_held(&self, ticket_id: &str) -> bool {
        let held = self.held.iter().filter(|held| held.left > 0);
        let mut all = held.chain(&self.undoing);
        all.any(|held| held.before.id == ticket_id)
    }

    /// Takes back the last "Publish".
    pub fn undo(&mut self, tx: &mut Tx) {
        // The second half of a double tap on "Publish" does not count.
        let can_undo = |held: &Held| {
            held.left > 0 && held.since.is_some_and(|since| tx.clock() - since >= MOMENT)
        };
        let Some(held) = self.held.pop_if(|held| can_undo(held)) else {
            return;
        };
        self.send(Command::TakeBack(held.done.clone()));
        self.undoing.push(held);
    }

    /// Returns to the photo, now that its "Publish" will never be sent.
    fn taken_back(&mut self, id: &str, tx: &mut Tx) {
        let Some(n) = self.undoing.iter().position(|held| held.done.id == id) else {
            return;
        };
        let held = self.undoing.remove(n);
        if let Act::RemovePlace(place) = held.done.act {
            return self.removal_taken_back(place, held.before, tx);
        }
        let (walk_id, ticket_id) = (held.done.walk_id, held.before.id.clone());
        if let Some(ticket) = self.any_ticket_mut(&ticket_id) {
            *ticket = held.before;
        }
        if walk_id == WITHOUT_PHOTO {
            if *self.pages.top() == Page::Stale {
                self.show_photo(walk_id, ticket_id, tx);
            }
            return;
        }
        self.tab = Tab::Inbox;
        let page = Page::Photo {
            walk_id: walk_id.clone(),
            ticket_id: ticket_id.clone(),
        };
        let below = self.pages.entries().iter().rev().nth(1);
        match self.pages.top() {
            open if *open == page => {}
            // It is still sliding away.
            Page::Photo { .. } if below == Some(&page) => self.back(tx),
            Page::Photo { .. } if !self.is_from_edit() => {
                self.show_photo(walk_id, ticket_id, tx);
            }
            Page::Home => self.open_photo(ticket_id, tx),
            // From elsewhere, it is enough that it is among those to do again.
            _ => {}
        }
    }

    /// Once the next photo has slid over the last one, the way back leads to the list again.
    fn tidy_pages(&mut self) {
        let is_photo = |page: &&Page| matches!(page, Page::Photo { .. });
        let resting = !self.pages.is_transitioning() && !self.pages.is_swiping();
        if resting {
            self.leaving.clear();
        }
        if !resting || self.pages.entries().iter().filter(is_photo).count() < 2 {
            return;
        }
        let entries = self.pages.entries();
        let last = entries.iter().rposition(|page| is_photo(&page));
        let kept = entries
            .iter()
            .enumerate()
            .filter(|(n, page)| !is_photo(page) || Some(*n) == last)
            .map(|(_, page)| page.clone())
            .collect();
        if let Some(pages) = NavigationStackState::with_entries(kept) {
            self.pages = pages;
        }
    }

    pub fn back(&mut self, tx: &mut Tx) {
        self.menu = None;
        if let Some(left) = NavigationStack::pop(&mut self.pages, tx) {
            self.left(&left);
        }
    }

    fn left(&mut self, page: &Page) {
        if *page == Page::Diagnostics {
            self.preview.close();
        }
        if let Page::Photo { walk_id, ticket_id } = page {
            self.forget_inputs();
            if walk_id == WITHOUT_PHOTO {
                let empty = self.any_ticket(ticket_id).is_some_and(|ticket| {
                    to_check(ticket) && ticket.changes.is_empty() && ticket.problem.is_none()
                });
                if empty && !self.is_saving(ticket_id) {
                    self.put_away(ticket_id, &Act::Remove);
                }
                self.want_tiles();
                self.want_stale();
            }
        }
        if matches!(page, Page::Edits | Page::Edit(_)) {
            self.left_edits(page);
        }
        if let Page::EditMap(id) = page {
            // The large map may have pushed out what the small one needs.
            self.show_edit_map(*id, self.map_size.0);
        }
        if *page == Page::Stale {
            self.left_stale();
        }
        if *page == Page::Removal {
            self.left_removal();
        }
    }

    pub fn tickets(&self, walk_id: &str) -> &[Ticket] {
        self.details
            .get(walk_id)
            .map_or(&[], |detail| &detail.tickets)
    }

    /// A ticket of any walk.
    pub fn any_ticket(&self, ticket_id: &str) -> Option<&Ticket> {
        let mut tickets = self.details.values().flat_map(|detail| &detail.tickets);
        tickets.find(|ticket| ticket.id == ticket_id)
    }

    fn any_ticket_mut(&mut self, ticket_id: &str) -> Option<&mut Ticket> {
        let details = self.details.values_mut();
        let mut tickets = details.flat_map(|detail| &mut detail.tickets);
        tickets.find(|ticket| ticket.id == ticket_id)
    }

    /// Whether a decision about this ticket is still on its way to the server.
    pub fn is_saving(&self, ticket_id: &str) -> bool {
        self.about(ticket_id).next().is_some()
    }

    /// The decisions about a ticket that are on their way to the server.
    fn about(&self, ticket_id: &str) -> impl DoubleEndedIterator<Item = &Decided> {
        let about = move |decided: &&Decided| decided.ticket_id == ticket_id;
        self.unsent.iter().filter(about)
    }

    fn decided(&mut self, ticket_id: &str, act: Act) -> Option<Decided> {
        let walk_id = self.walk_of(ticket_id)?;
        self.decided += 1;
        Some(Decided {
            id: new_id(),
            osm_id: self.osm_id,
            order: self.decided,
            walk_id,
            ticket_id: ticket_id.to_owned(),
            revision: self.any_ticket(ticket_id)?.revision,
            after: self.about(ticket_id).last().map(|last| last.id.clone()),
            act,
        })
    }

    fn act(&mut self, ticket_id: &str, act: Act) {
        let Some(decided) = self.decided(ticket_id, act) else {
            return;
        };
        self.unsent.push(decided.clone());
        self.notice = None;
        self.send(Command::Act(decided));
    }

    /// The server has answered to the oldest decision about a ticket.
    fn acted(&mut self, ticket_id: &str) {
        let mut all = self.unsent.iter();
        if let Some(n) = all.position(|decided| decided.ticket_id == ticket_id) {
            self.unsent.remove(n);
        }
    }

    /// Records what the mapper decided in a step, and goes back to the list.
    pub fn record(&mut self, ticket_id: &str, keys: &[String], decision: Decision, tx: &mut Tx) {
        if self.has_been_seen(tx) {
            self.decide(ticket_id, keys, decision, None);
            self.go_on(tx);
        }
    }

    /// Decides about changes. The screen shows it at once, and the server hears of it later.
    pub fn decide(
        &mut self,
        ticket_id: &str,
        keys: &[String],
        decision: Decision,
        value: Option<&str>,
    ) {
        for key in keys {
            let Some(ticket) = self.any_ticket_mut(ticket_id) else {
                continue;
            };
            let decide = Decide {
                expected_revision: 0,
                key: key.clone(),
                decision,
                value: value.map(str::to_owned),
            };
            if show_decision(ticket, &decide) {
                self.act(ticket_id, Act::Decide(decide));
            }
        }
    }

    /// Starts writing other values for the changes of a step.
    pub fn start_editing(&mut self, step: &Step, tx: &mut Tx) {
        let changes = step.changes.iter().take(self.edits.len());
        self.editing = changes.clone().map(|change| change.key.clone()).collect();
        for (edit, change) in self.edits.iter_mut().zip(changes) {
            *edit = TextEdit::new(change.value.clone().unwrap_or_default());
        }
        // The text on the photo, as large as possible, unless the mapper found a better view.
        self.look = Look::Step;
        tx.focus_when_shown("edit-0", false);
    }

    /// Records what was written. An empty line leaves the value out.
    pub fn save_edits(&mut self, ticket_id: &str, tx: &mut Tx) {
        let edits: Vec<_> = self
            .editing
            .iter()
            .cloned()
            .zip(self.edits.clone())
            .collect();
        let edits = edits
            .into_iter()
            .map(|(key, edit)| (key, edit.text.trim().to_owned()));
        let edits: Vec<_> = edits.collect();
        // While it can still be corrected.
        let mut values = edits.iter().filter(|(_, value)| !value.is_empty());
        if let Some(error) = values.find_map(|(key, value)| check(key, value).err()) {
            let words = error.to_string();
            self.notice = Some(format!("Not saved: {words}"));
            return;
        }
        self.editing.clear();
        for (key, value) in edits {
            let keys = std::slice::from_ref(&key);
            match value.as_str() {
                "" => self.decide(ticket_id, keys, Decision::Rejected, None),
                value if self.has_change(ticket_id, &key) => {
                    self.decide(ticket_id, keys, Decision::Accepted, Some(value));
                }
                // The app shows it once it is compared with the map, a moment later.
                value => self.act(
                    ticket_id,
                    Act::Decide(Decide {
                        expected_revision: 0,
                        key,
                        decision: Decision::Accepted,
                        value: Some(value.to_owned()),
                    }),
                ),
            }
        }
        self.go_on(tx);
    }

    fn has_change(&self, ticket_id: &str, key: &str) -> bool {
        let ticket = self.any_ticket(ticket_id);
        ticket.is_some_and(|ticket| ticket.changes.iter().any(|change| change.key == key))
    }

    fn is_open(&self, ticket_id: &str) -> bool {
        matches!(self.page(), Page::Photo { ticket_id: open, .. } if open == ticket_id)
    }

    /// Whether this photo is on the screen and not on its way to the map.
    fn can_remove(&self, ticket_id: &str) -> bool {
        self.is_open(ticket_id)
            && self
                .any_ticket(ticket_id)
                .is_some_and(|ticket| review::can_remove(ticket) || self.is_elsewhere(ticket))
    }

    /// Deletes a photo for good. It asks before that, unless the photo could not be read, because then
    /// there is hardly anything to lose.
    pub fn remove(&mut self, ticket_id: &str, tx: &mut Tx) {
        self.menu = None;
        if self
            .any_ticket(ticket_id)
            .is_some_and(|ticket| ticket.stuck)
        {
            self.finish(ticket_id, Act::Remove, tx);
        } else if self.has_been_seen(tx) && self.can_remove(ticket_id) {
            self.ask(Ask::Remove(ticket_id.to_owned()));
        }
    }

    /// Whether this photo is on the screen with nothing left to decide.
    fn can_publish(&self, ticket_id: &str) -> bool {
        self.is_open(ticket_id)
            && self.draft(ticket_id).sent.is_none()
            && self.any_ticket(ticket_id).is_some_and(|ticket| {
                to_check(ticket)
                    && (!ticket.photos.is_empty()
                        || review::can_send_map_edit(ticket) && !self.is_saving(ticket_id))
                    && self.current_step(ticket).is_none()
                    && review::open_steps(ticket, &self.draft(ticket_id)) == 0
            })
    }

    /// Sends a photo to the map and opens the next one. The first time, it asks before that. Without an account,
    /// it leads to signing in instead.
    pub fn publish(&mut self, ticket_id: &str, tx: &mut Tx) {
        if !self.can_publish(ticket_id) {
            return;
        }
        if self.any_ticket(ticket_id).is_some_and(|it| it.is_example) {
            if self.has_been_seen(tx) {
                self.menu = None;
                self.ask(Ask::Example(ticket_id.to_owned()));
            }
            return;
        }
        if !self.is_signed_in {
            if self.has_been_seen(tx) {
                self.menu = None;
                self.ask(Ask::SignIn(ticket_id.to_owned()));
            }
            return;
        }
        if self.knows_publishing {
            return self.finish(ticket_id, Act::Done, tx);
        }
        if self.has_been_seen(tx) {
            self.menu = None;
            self.ask(Ask::Publish(ticket_id.to_owned()));
        }
    }

    /// The mapper knows now what happens with their own photos, so this goes back to the list.
    fn finish_example(&mut self, ticket_id: &str, tx: &mut Tx) {
        let Some(before) = self.any_ticket(ticket_id).cloned() else {
            return;
        };
        self.leaving.insert(ticket_id.to_owned(), before);
        self.put_away(ticket_id, &Act::Done);
        self.back(tx);
    }

    /// Finishes a photo and opens the next one. If it was finished before, this goes back.
    pub fn finish(&mut self, ticket_id: &str, act: Act, tx: &mut Tx) {
        self.menu = None;
        if !matches!(act, Act::Done | Act::Skip | Act::Remove) || !self.has_been_seen(tx) {
            return;
        }
        let Some(before) = self.any_ticket(ticket_id).cloned() else {
            return;
        };
        if act == Act::Done {
            // It is saved now, but sent in a moment, unless the mapper takes it back.
            let Some(done) = self.decided(ticket_id, Act::Done) else {
                return;
            };
            self.send(Command::Hold(done.clone()));
            self.held.push(Held {
                done,
                before: before.clone(),
                since: None,
                left: TIME_TO_UNDO as u32,
            });
            if let Some(ticket) = self.any_ticket_mut(ticket_id) {
                show(ticket, &act);
            }
        } else {
            self.put_away(ticket_id, &act);
        }
        let from_map =
            matches!(self.pages.top(), Page::Photo { walk_id, .. } if walk_id == WITHOUT_PHOTO);
        let was_open = to_check(&before) && !from_map;
        if from_map && act == Act::Done {
            self.survey.chosen = None;
        }
        self.leaving.insert(ticket_id.to_owned(), before);
        if was_open {
            self.next_photo(tx);
        } else {
            self.back(tx);
        }
    }

    /// Skips or removes a photo, or finishes the example.
    pub(crate) fn put_away(&mut self, ticket_id: &str, act: &Act) {
        self.act(ticket_id, act.clone());
        if let Some(ticket) = self.any_ticket_mut(ticket_id) {
            show(ticket, act);
        }
        if *act == Act::Remove {
            for detail in self.details.values_mut() {
                detail.tickets.retain(|ticket| ticket.id != ticket_id);
            }
            self.removed.insert(ticket_id.to_owned());
        }
    }

    /// Checks a skipped photo after all. It is then in the inbox.
    pub fn reopen(&mut self, ticket_id: &str) {
        self.tab = Tab::Inbox;
        self.act(ticket_id, Act::Reopen);
    }

    /// Takes back "Publish" of somebody who is not signed in any more. It can then be published by whoever is.
    pub fn take_back(&mut self, ticket_id: &str) {
        self.tab = Tab::Inbox;
        self.act(ticket_id, Act::TakeBack);
    }

    /// Hands everything about a photo over to ChatGPT, where the mapper asks how to map it.
    /// PinholeActivity.kt opens that app, or lets the mapper choose another one.
    pub fn ask_chatgpt(&mut self, ticket_id: &str, tx: &mut Tx) {
        self.menu = None;
        let Some(ticket) = self.any_ticket(ticket_id) else {
            return;
        };
        let share = self.question(ticket);
        if share.files.is_empty() {
            self.notice = Some("The photo is not loaded yet, so ChatGPT only got the text".into());
        }
        // An app may take only the photo. Then the text can be pasted.
        tx.copy(share.text.clone().unwrap_or_default());
        tx.share(share, "photo-menu", |s: &mut Self, result, _| {
            if let Err(error) = result {
                s.notice = Some(format!("ChatGPT could not be opened: {error}"));
            }
        });
    }

    fn question(&self, ticket: &Ticket) -> Share {
        let photo = ticket.photos.first();
        let file = photo.and_then(|photo| self.files.get(&photo.sha256));
        let file = file.filter(|file| file.is_file());
        let step = self.current_step(ticket);
        let is_choosing = step
            .as_ref()
            .is_some_and(|step| step.ask == review::Ask::Place);
        let marked = self.draft(&ticket.id).object.filter(|_| is_choosing);
        let mut places = self.map_places(&ticket.id).iter();
        let now = Now {
            marked: places.find(|place| Some(place.object) == marked),
            writing: self
                .editing
                .iter()
                .zip(&self.edits)
                .map(|(key, edit)| (key.as_str(), edit.text.trim()))
                .collect(),
            step: step.map(|step| step.title),
        };
        let share = Share::new().text(question::about(ticket, &now, file.is_some()));
        match file {
            Some(file) => share.file(file),
            None => share,
        }
    }

    /// What the mapper is doing with this ticket.
    pub fn draft(&self, ticket_id: &str) -> Draft {
        let mut draft = if self.draft.ticket_id == ticket_id {
            self.draft.clone()
        } else {
            Draft::default()
        };
        draft.sent = self.sent_place(ticket_id);
        draft
    }

    /// The answer about the place that is on its way to the server.
    fn sent_place(&self, ticket_id: &str) -> Option<SentPlace> {
        let answer = self.about(ticket_id).rev().find_map(|decided| {
            let Act::Place(answer) = &decided.act else {
                return None;
            };
            Some(answer)
        })?;
        if answer.kind.is_some() {
            return Some(SentPlace::Detail);
        }
        let ticket = self.any_ticket(ticket_id)?;
        let suggested = ticket.suggestion.iter().flat_map(|all| &all.places);
        let near = self.near.get(ticket_id).into_iter().flatten();
        let mut places = suggested.chain(near);
        let mut find = |object| places.find(|place| Some(place.object) == object);
        if answer.answer == PlaceAnswer::Same {
            // After a restart, the app may not know its name any more.
            let name = find(answer.object).map_or_else(|| "On the map".into(), place_name);
            return Some(SentPlace::Place(name, "chosen"));
        }
        let known = ticket.place.as_ref();
        let known = known.filter(|place| place.answer == PlaceAnswer::New);
        let replaced = known.map(|place| place.replaces.as_ref().map(|old| old.object));
        if replaced == Some(answer.replaces) {
            return Some(SentPlace::Detail);
        }
        let old = answer.replaces.map(|object| find(Some(object)));
        let words = new_place(old.map(|old| old.map_or(&NO_TAGS, |old| &old.tags)));
        Some(SentPlace::Place(words, "new"))
    }

    fn draft_mut(&mut self, ticket_id: &str) -> &mut Draft {
        if self.draft.ticket_id != ticket_id {
            self.draft = Draft {
                ticket_id: ticket_id.to_owned(),
                ..Draft::default()
            };
        }
        &mut self.draft
    }

    pub fn open_kinds(&mut self, ticket_id: &str) {
        self.filter = TextEdit::default();
        self.draft_mut(ticket_id).all_kinds = true;
    }

    pub fn close_kinds(&mut self) {
        self.filter = TextEdit::default();
        self.draft.all_kinds = false;
    }

    /// Show the suggestion immediately, while the other pins are still on their way.
    pub fn map_places(&self, id: &str) -> &[Place] {
        self.near
            .get(id)
            .map(Vec::as_slice)
            .or_else(|| Some(self.any_ticket(id)?.suggestion.as_ref()?.places.as_slice()))
            .unwrap_or_default()
    }

    /// The address of a pin without one of its own. None if the app does not know the houses there.
    pub fn address_at(&self, id: &str, at: Location) -> Option<PinAddress> {
        self.addresses.get(id)?.at(at)
    }

    /// The address of a place: its own, or that of its building.
    pub fn address_of(&self, id: &str, place: &Place) -> Option<PinAddress> {
        if let Some(own) = own_address(&place.tags) {
            return Some(PinAddress::One(own));
        }
        let found = self.address_at(id, place.location)?;
        // The middle of an area can be outside of it, so that says nothing.
        let is_point = place.object.kind == ObjectType::Node;
        (is_point || found != PinAddress::Outside).then_some(found)
    }

    fn begin_place(&mut self, id: &str) {
        let Some(ticket) = self.any_ticket(id) else {
            return;
        };
        let Some(photo) = ticket.location else { return };
        let object = review::initial_object(ticket);
        let saved = ticket.place.as_ref();
        let replaces = saved.and_then(|place| Some(place.replaces.as_ref()?.object));
        let centre = self
            .map_places(id)
            .iter()
            .find(|p| Some(p.object) == object)
            .map(|p| p.location)
            .or_else(|| saved?.location)
            .unwrap_or(photo);
        // Without a suggestion, it is probably one of the pins. The mapper says so if it is none.
        let is_open = saved.is_none() && review::is_by_hand(ticket);
        let draft = self.draft_mut(id);
        draft.object = object;
        draft.placing = (object.is_none() && !is_open).then_some(Placing { replaces });
        self.map = View { centre, zoom: 19.0 };
        self.map_size = (0.0, 0.0);
        self.look_around(id);
    }

    /// Only the visible map owns the viewport during a page transition.
    pub fn size_map(&mut self, id: &str, inline: bool, size: (f32, f32), text: TextSize) {
        let active = match self.page() {
            Page::Photo { ticket_id, .. } => inline && ticket_id == id,
            Page::Map { ticket_id, .. } => !inline && ticket_id == id,
            _ => false,
        };
        if active && (self.map_size, self.map_text) != (size, text) {
            self.map_size = size;
            self.map_text = text;
            self.mark_place(id, self.draft(id).object);
        }
    }

    /// What floats at the top of the map.
    pub fn messages(&self) -> Vec<&str> {
        let offline = self.offline.as_ref().map(|_| OFFLINE);
        self.notice.as_deref().into_iter().chain(offline).collect()
    }

    /// Marks a place on the map, which opens its card. It is not an answer yet.
    fn mark_place(&mut self, ticket_id: &str, object: Option<ObjectId>) {
        self.draft_mut(ticket_id).object = object;
        if let Some(place) = self
            .map_places(ticket_id)
            .iter()
            .find(|place| Some(place.object) == object)
        {
            let room = if matches!(self.page(), Page::Photo { .. }) {
                map::preview_room(self.map_size, self.map_text)
            } else {
                let address = self.address_of(ticket_id, place);
                let size = self.map_size;
                map::room(
                    place,
                    address.as_ref(),
                    &self.messages(),
                    self.map_text,
                    size,
                )
            };
            self.map = self.map.with_room(self.map_size, place.location, room);
        }
        self.want_tiles();
    }

    /// The photo shows this place.
    pub fn choose_place(&mut self, ticket_id: &str, object: ObjectId, tx: &mut Tx) {
        let Some(ticket) = self.any_ticket(ticket_id) else {
            return;
        };
        let known = ticket.place.as_ref().and_then(|place| place.object);
        if known == Some(object) {
            self.draft = Draft::default();
            return self.go_on(tx);
        }
        let answer = AnswerPlace {
            expected_revision: 0,
            answer: PlaceAnswer::Same,
            object: Some(object),
            replaces: None,
            location: None,
            kind: None,
        };
        self.send_answer(ticket_id, answer, tx);
    }

    pub fn accept_place(&mut self, id: &str, tx: &mut Tx) {
        if !self.has_been_seen(tx) {
            return;
        }
        if let Some(object) = self.draft(id).object {
            self.choose_place(id, object, tx);
        } else {
            self.put_here(id, tx);
        }
    }

    pub fn expand_map(&mut self, id: &str, tx: &mut Tx) {
        if self.has_been_seen(tx) {
            NavigationStack::push(
                &mut self.pages,
                Page::Map {
                    ticket_id: id.to_owned(),
                },
                tx,
            );
        }
    }

    /// From now on, the middle of the map is where a new place goes.
    pub fn start_placing(&mut self, ticket_id: &str, tx: &mut Tx) {
        self.place_new(ticket_id);
        tx.motion(Spring::new(0.35, 0.0));
    }

    fn place_new(&mut self, ticket_id: &str) {
        /// Close enough to tell one door from the next.
        const CLOSE: f64 = 19.0;
        let draft = self.draft_mut(ticket_id);
        draft.object = None;
        draft.placing = Some(Placing::default());
        if self.map.zoom < CLOSE {
            self.move_map(View {
                zoom: CLOSE,
                ..self.map
            });
        }
    }

    /// The mapper looks at the places again.
    pub fn stop_placing(&mut self) {
        self.draft.placing = None;
    }

    /// Puts a new place in the middle of the map.
    pub fn put_here(&mut self, ticket_id: &str, tx: &mut Tx) {
        let Some(placing) = self.draft(ticket_id).placing else {
            return;
        };
        let answer = AnswerPlace {
            expected_revision: 0,
            answer: PlaceAnswer::New,
            object: None,
            replaces: placing.replaces,
            location: Some(self.map.centre),
            kind: None,
        };
        self.leave_map(tx);
        self.send_answer(ticket_id, answer, tx);
    }

    /// The photo shows a new place where another one was. The old one is deleted.
    pub fn replace_place(&mut self, ticket_id: &str, object: ObjectId, tx: &mut Tx) {
        let mut near = self.map_places(ticket_id).iter();
        if !near.any(|place| place.object == object) {
            return;
        }
        let answer = AnswerPlace {
            expected_revision: 0,
            answer: PlaceAnswer::New,
            object: None,
            replaces: Some(object),
            // Where the old one is.
            location: None,
            kind: None,
        };
        self.leave_map(tx);
        self.send_answer(ticket_id, answer, tx);
    }

    fn leave_map(&mut self, tx: &mut Tx) {
        if matches!(self.pages.top(), Page::Map { .. }) {
            self.back(tx);
        }
    }

    /// The mapper chose what kind of business it is.
    pub fn choose_kind(&mut self, ticket_id: &str, kind: &str, tx: &mut Tx) {
        let place = self.any_ticket(ticket_id).and_then(|t| t.place.as_ref());
        let Some(place) = place else { return };
        let is_new = place.answer == PlaceAnswer::New;
        let answer = AnswerPlace {
            expected_revision: 0,
            answer: place.answer,
            object: place.object,
            replaces: place.replaces.as_ref().map(|old| old.object),
            location: place.location.filter(|_| is_new),
            kind: Some(kind.to_owned()),
        };
        self.send_answer(ticket_id, answer, tx);
    }

    fn send_answer(&mut self, ticket_id: &str, answer: AnswerPlace, tx: &mut Tx) {
        self.draft_mut(ticket_id).placing = None;
        self.act(ticket_id, Act::Place(answer));
        self.go_on(tx);
    }

    /// Asks for every place nearby, once.
    pub fn look_around(&mut self, ticket_id: &str) {
        if !self.near.contains_key(ticket_id) {
            self.fetch_places(ticket_id);
        }
    }

    fn fetch_places(&self, ticket_id: &str) {
        self.send(Command::Places(ticket_id.to_owned()));
    }

    pub fn move_map(&mut self, view: View) {
        self.map = view;
        self.want_tiles();
        self.want_stale();
    }

    /// One finger on the map: drags it, or taps something.
    pub fn touch_map(&mut self, ticket_id: &str, drag: &Drag, tx: &mut Tx) {
        if self.drag_map(drag, tx) {
            self.tap_map(ticket_id, (drag.x, drag.y), drag.clicks, tx);
        }
    }

    /// One finger on a map. Returns whether it was a tap, which did not move anything.
    pub fn drag_map(&mut self, drag: &Drag, tx: &mut Tx) -> bool {
        match drag.phase {
            Phase::Down => self.grabbed = Some(self.map),
            Phase::Move => {
                if let Some(grabbed) = self.grabbed {
                    self.move_map(grabbed.dragged(drag.dx, drag.dy));
                }
            }
            Phase::Up => {
                let Some(grabbed) = self.grabbed.take().filter(|_| !drag.cancelled) else {
                    return false;
                };
                if drag.dx.hypot(drag.dy) < STILL {
                    self.map = grabbed;
                    return true;
                }
                let [vx, vy] = drag.velocity;
                if vx.hypot(vy) > FLING {
                    self.move_map(self.map.dragged(vx * GLIDE, vy * GLIDE));
                    tx.motion(Spring::new(0.6, 0.0));
                }
            }
        }
        false
    }

    /// Two taps: twice as large, around this point.
    pub fn come_closer(&mut self, at: (f32, f32)) {
        self.zoom_map(1.0, at);
    }

    fn zoom_map(&mut self, by: f64, at: (f32, f32)) {
        let farthest = match self.pages.top() {
            Page::EditMap(_) => WORLD,
            _ => FARTHEST,
        };
        self.move_map(self.map.zoomed(self.map_size, by, at, farthest));
    }

    /// Opens the card of the place at this point, or closes it. A new place goes to where the map
    /// was tapped, unless that is a place: then the mapper chooses again. Tapping twice comes
    /// closer.
    fn tap_map(&mut self, ticket_id: &str, at: (f32, f32), clicks: u32, tx: &mut Tx) {
        let draft = self.draft(ticket_id);
        let found = self.place_at(ticket_id, at);
        if found.is_some() || draft.object.is_some() {
            self.stop_placing();
            return self.mark_place(ticket_id, found);
        }
        if clicks == 2 {
            self.come_closer(at);
        } else if draft.placing.is_some() {
            let (w, h) = self.map_size;
            self.move_map(self.map.dragged(w / 2.0 - at.0, h / 2.0 - at.1));
            tx.motion(Spring::new(0.3, 0.0));
        }
    }

    /// The place closest to a tap, if the finger can have meant it.
    fn place_at(&self, ticket_id: &str, (x, y): (f32, f32)) -> Option<ObjectId> {
        const REACH: f32 = 30.0;
        let far = |place: &Place| {
            let at = self.map.position(self.map_size, place.location);
            (at.0 - x).hypot(at.1 - y)
        };
        let near = self.map_places(ticket_id).iter();
        let reached = near
            .map(|place| (place, far(place)))
            .filter(|(_, far)| *far < REACH);
        let closest = reached.min_by(|a, b| a.1.total_cmp(&b.1));
        closest.map(|(place, _)| place.object)
    }

    /// Two fingers on the map: `at` is the point between them, and None when they leave.
    pub fn pinch_map(&mut self, at: Option<(f32, f32)>, delta: f32) {
        // The finger that came first does not drag the map any more.
        self.grabbed = None;
        let before = std::mem::replace(&mut self.pinched, at);
        let Some(at) = at else { return };
        // Two fingers can also move the map.
        let (dx, dy) = before.map_or((0.0, 0.0), |before| (at.0 - before.0, at.1 - before.1));
        let by = f64::from(1.0 + delta).max(0.1).log2();
        self.map = self.map.dragged(dx, dy);
        self.zoom_map(by, at);
    }

    /// The squares to draw. Until all of them are there, others stand in below them.
    pub fn shown_tiles(&self, map: &View, size: (f32, f32)) -> Vec<Tile> {
        let mut right = map.tiles(size);
        let all = right.len();
        right.retain(|tile| self.tiles.contains_key(&tile.id));
        if right.len() == all {
            return right;
        }
        let known = self.tiles.keys().copied();
        let mut tiles = map.stand_ins(size, known);
        tiles.extend(right);
        tiles
    }

    pub fn want_tiles(&mut self) {
        self.fetch_tiles(&self.map.clone(), self.map_size);
    }

    /// Fetches what is missing on a map of this size, and forgets what other maps needed.
    pub fn fetch_tiles(&mut self, map: &View, size: (f32, f32)) {
        let shown = map.tiles(size);
        // Far more than one screen needs.
        if self.tiles.len() > 220 {
            let level = shown.first().map_or(0, |tile| tile.id.z);
            let drawn: HashSet<_> = self
                .shown_tiles(map, size)
                .iter()
                .map(|tile| tile.id)
                .collect();
            self.tiles
                .retain(|id, _| drawn.contains(id) || id.z == level && drawn.len() < 60);
            if self.tiles.len() > 220 {
                self.tiles.retain(|id, _| drawn.contains(id));
            }
        }
        let missing = shown
            .into_iter()
            .map(|tile| tile.id)
            .filter(|id| !self.tiles.contains_key(id))
            .map(Piece::colored)
            .collect();
        self.card_asked.clear();
        self.send(Command::Tiles(missing));
    }

    /// The photo shows the place whose card is open.
    pub fn use_place(&mut self, ticket_id: &str, object: ObjectId, tx: &mut Tx) {
        self.leave_map(tx);
        self.choose_place(ticket_id, object, tx);
    }

    pub fn ticket(&self, walk_id: &str, ticket_id: &str) -> Option<&Ticket> {
        let mut tickets = self.tickets(walk_id).iter();
        tickets.find(|ticket| ticket.id == ticket_id)
    }

    /// The ticket of a page that slides away, as it was.
    pub fn leaving(&self, ticket_id: &str) -> Option<&Ticket> {
        let is_open = self.is_open(ticket_id);
        self.leaving.get(ticket_id).filter(|_| !is_open)
    }

    pub fn apply(&mut self, news: News) {
        self.only_in_front |= background::OURS.only_in_front();
        match news {
            News::Everything {
                walks,
                local,
                added_to,
            } => {
                self.walks = walks.iter().map(|detail| detail.walk.clone()).collect();
                self.knows_walks = true;
                self.local = local;
                if let Some(walk_id) = added_to {
                    self.picked.remove(&walk_id);
                }
                let there: HashSet<_> = walks.iter().map(|detail| detail.walk.id.clone()).collect();
                self.details.retain(|id, _| there.contains(id));
                for detail in walks {
                    self.put_detail(detail);
                }
            }
            News::Device(device) => self.device = Some(device),
            News::Failing(why) => self.ai_trouble = why,
            News::Activating(is) => self.is_activating = is,
            News::NotActivated(trouble) => self.not_activated(trouble),
            News::Thumbnail(sha256, bytes) => {
                if let Some(image) = self.images.as_ref().map(|images| images.load(bytes)) {
                    self.put_thumbnail(sha256, image);
                }
            }
            News::Large(sha256, path, bytes) => {
                self.files.insert(sha256.clone(), path);
                if let Some(images) = &self.images {
                    self.large.push((sha256, images.load(bytes)));
                    // Each takes about 12 MB of memory.
                    if self.large.len() > 4 {
                        self.large.remove(0);
                    }
                }
            }
            News::Here(here) => self.here = here,
            News::Removals(removals) => self.removals = removals,
            News::NotRemoved(place, why) => self.not_removed(&place, why),
            News::Saved(ticket) => {
                let ticket = *ticket;
                let id = ticket.id.clone();
                let had_place = self.sent_place(&id).is_some();
                self.acted(&id);
                if !self.is_saving(&id) {
                    if had_place && self.draft.ticket_id == id {
                        self.draft = Draft::default();
                    }
                    let held = self.held.iter_mut().filter(|held| held.left > 0);
                    let mut held = held.chain(&mut self.undoing);
                    let held = held.find(|held| held.before.id == id);
                    let state = held.map(|held| {
                        held.before = ticket.clone();
                        TicketState::Ready
                    });
                    if let Some(known) = self.any_ticket_mut(&id) {
                        *known = ticket;
                        known.state = state.unwrap_or(known.state);
                    }
                }
            }
            News::Removed(ticket_id) => self.acted(&ticket_id),
            News::NotSaved(ticket_id, real) => {
                self.removed.remove(&ticket_id);
                self.acted(&ticket_id);
                if let Some((real, known)) = real.zip(self.any_ticket_mut(&ticket_id)) {
                    *known = *real;
                }
                // It built on what was refused.
                let is_void = |held: &mut Held| held.left > 0 && held.before.id == ticket_id;
                let void: Vec<_> = self.held.extract_if(.., is_void).collect();
                for held in void {
                    self.send(Command::TakeBack(held.done));
                }
            }
            News::Places(ticket_id, places) => {
                let selected = self.draft(&ticket_id).object;
                let missing = selected.is_some()
                    && !self
                        .map_places(&ticket_id)
                        .iter()
                        .any(|p| Some(p.object) == selected);
                self.near.insert(ticket_id.clone(), places.places);
                match places.addresses {
                    Some(addresses) => self.addresses.insert(ticket_id.clone(), addresses),
                    None => self.addresses.remove(&ticket_id),
                };
                if missing {
                    self.mark_place(&ticket_id, selected);
                }
            }
            News::Tile(tile, bytes) => {
                if let Some(images) = &self.images {
                    self.tiles.insert(tile, images.load(bytes));
                }
            }
            News::QuietTile(tile, quiet) => {
                if let Some(images) = &self.images {
                    let image = images.rgba(quiet.width, quiet.height, quiet.pixels);
                    self.quiet_tiles.insert(tile, image);
                }
            }
            News::RememberedEdits(edits) => self.remember_edits(edits),
            News::Edits(wish, answer) => self.got_edits(wish, answer),
            News::Published(objects) => self.survey.published(&objects),
            News::Surveyed(block, found) => self.surveyed(block, found),
            News::Located(fix) => self.located(fix),
            News::Offline(why) => self.offline = why,
            News::LeftOut(more) => self.left_out.add(more),
            News::Notice(text) => self.notice = Some(text),
            News::Plan(plan) => self.plan = plan,
            News::Ai(choice) => self.ai = choice,
            News::KnowsPublishing => self.knows_publishing = true,
            News::ShowFrom(age) => self.oldness = age,
            News::MayOffer => {
                self.may_offer = true;
                self.can_ask = notifications::can_ask();
            }
            News::Newer {
                version,
                is_offered,
            } => {
                self.newer = Some(version);
                if is_offered {
                    self.offer_update();
                }
            }
            News::TooOld => self.is_too_old = true,
            News::Accounts {
                owner,
                is_signed_in,
                has_pinhole,
            } => self.connected(owner, is_signed_in, has_pinhole),
            News::Deleted => self.start_over(),
            News::NotSignedIn(trouble) => self.not_signed_in(trouble),
            News::Unsent(unsent) => {
                let removed = unsent.iter().filter(|decided| decided.act == Act::Remove);
                self.removed = removed.map(|decided| decided.ticket_id.clone()).collect();
                self.decided = unsent.last().map_or(0, |last| last.order);
                self.unsent = unsent;
            }
            // These need the window, see `hear`.
            News::Browse(_) | News::TakenBack(_) | News::GoOn(_) | News::Editing(_) => {}
        }
    }

    /// What the phone is connected to now. The photos are the same as before.
    fn connected(&mut self, owner: Owner, is_signed_in: bool, has_pinhole: bool) {
        if self.osm_id != owner.osm_id {
            // These are somebody else's edits.
            self.log = Log::default();
        }
        self.osm_id = owner.osm_id;
        self.me = if owner.is_guest() {
            Me::Guest
        } else {
            Me::In(owner.name)
        };
        self.is_signed_in = is_signed_in;
        if !has_pinhole {
            self.device = None;
        }
        self.has_pinhole = has_pinhole;
        self.notice.take_if(|notice| notice == SIGNING_IN);
    }

    fn not_signed_in(&mut self, trouble: Trouble) {
        self.notice = match trouble {
            Trouble::Denied => Some("You did not allow it, so you are not signed in".into()),
            Trouble::Expired => Some("Signing in took too long. Please try again".into()),
            Trouble::Failed(why) => Some(format!("Signing in did not work: {why}")),
        };
    }

    fn not_activated(&mut self, trouble: device::Trouble) {
        let words = match trouble {
            device::Trouble::NotAccepted if self.plan.plan.is_none() => {
                return self.ask(Ask::NotAccepted);
            }
            device::Trouble::NotAccepted => "Pinhole AI does not work on this phone",
            device::Trouble::NoProof => {
                "This phone could not confirm that it is genuine. Check the connection and try again"
            }
            device::Trouble::Unreachable | device::Trouble::TooOld => {
                "Pinhole AI cannot be reached now. Please try again later"
            }
        };
        self.notice = Some(words.into());
    }

    /// The mapper signed in from this editor. Android may have closed the app in between.
    fn go_on_with(&mut self, ticket_id: String, tx: &mut Tx) {
        if self.walk_of(&ticket_id).as_deref() == Some(WITHOUT_PHOTO) {
            if *self.pages.top() == Page::Home {
                self.open_stale(tx);
            }
            if *self.pages.top() == Page::Stale && self.any_ticket(&ticket_id).is_some_and(to_check)
            {
                self.show_photo(WITHOUT_PHOTO.into(), ticket_id, tx);
            }
        } else if !self.is_open(&ticket_id) && *self.pages.top() == Page::Home {
            self.open_photo(ticket_id, tx);
        }
    }

    fn put_detail(&mut self, mut detail: WalkDetail) {
        let id = detail.walk.id.clone();
        detail
            .tickets
            .retain(|ticket| !self.removed.contains(&ticket.id));
        // What the mapper decided a moment ago is newer than this answer.
        for ticket in &mut detail.tickets {
            if !self.is_held(&ticket.id) && !self.is_saving(&ticket.id) {
                continue;
            }
            if let Some(known) = self.ticket(&id, &ticket.id) {
                *ticket = known.clone();
                continue;
            }
            // It was decided before the app was closed.
            for decided in self.about(&ticket.id.clone()) {
                show(ticket, &decided.act);
            }
        }
        self.details.insert(id, detail);
    }
}

/// Changes a ticket as it will be a moment later. True if there was something to change.
fn show_decision(ticket: &mut Ticket, decide: &Decide) -> bool {
    let (key, value) = (&decide.key, decide.value.as_ref());
    let Some(change) = ticket.changes.iter_mut().find(|change| change.key == *key) else {
        return false;
    };
    if change.decision == decide.decision && value.is_none() {
        return false;
    }
    let before = change.decision;
    change.decision = decide.decision;
    if value.is_some() {
        if change.value.as_ref() != value {
            // They are read from the new value a moment later.
            change.new_hours = None;
        }
        change.value = value.cloned();
        if change.value == change.old {
            // What the map already says is no change.
            change.decision = Decision::Rejected;
        }
    }
    let decided = change.decision;
    if let Some(place) = ticket.place.as_ref().filter(|_| key == "name") {
        for change in &mut ticket.changes {
            if change.follows_name(place.answer) {
                let after = change.after_name(before, decided);
                change.decision = after.unwrap_or(change.decision);
            }
        }
    }
    true
}

/// Shows a decision before it is carried out. An answer about the place is shown by
/// [`State::draft`], and a skipped photo that is checked after all has to wait.
fn show(ticket: &mut Ticket, act: &Act) {
    if !to_check(ticket) {
        return;
    }
    match act {
        Act::Decide(decide) => {
            show_decision(ticket, decide);
            return;
        }
        Act::Done if ticket.is_example => ticket.state = TicketState::Sent,
        Act::Done => ticket.state = TicketState::Ready,
        Act::Skip | Act::Remove => ticket.state = TicketState::Skipped,
        // As if it had never been published.
        Act::TakeBack => ticket.state = TicketState::NeedsReview,
        Act::Place(_) | Act::Reopen | Act::RemovePlace(_) => return,
    }
    ticket.problem = None;
}

/// Lets the mapper choose photos. Those that are chosen together become a walk.
pub fn pick(tx: &mut Tx) {
    tx.pick_photos(
        PhotoPickerOptions::new().unlimited(),
        |s: &mut State, answer, _| match answer {
            Ok(Some(photos)) => s.add(photos),
            Ok(None) => {}
            Err(error) => s.notice = Some(format!("The photo picker failed: {error}")),
        },
    );
}

/// What every screen needs to draw itself.
pub struct Ui {
    pub theme: Theme,
    pub kit: Kit,
    /// Height of the clock and the battery at the top.
    pub top: f32,
    /// Height of Android's own buttons at the bottom, which every page ends above.
    pub bottom: f32,
    /// Width of the window.
    pub width: f32,
    /// Height of the window.
    pub height: f32,
    /// Height of the on-screen keyboard, or 0.
    pub keyboard: f32,
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let ui = Ui {
        theme: Theme::new(dark, TextSize::new(cx.system_text_scale())),
        kit: Kit::neutral(dark),
        top: cx.safe_area()[0],
        bottom: cx.safe_area()[2],
        width: cx.window_size().0,
        height: cx.window_size().1,
        // Where it will end, so that the page moves once and not with every frame. While a photo is
        // checked, the keyboard only counts for a line that is being written.
        keyboard: match s.pages.top() {
            Page::Photo { .. } if !s.is_writing() => 0.0,
            Page::Picture { .. } => 0.0,
            _ => cx.keyboard_inset_target(),
        },
    };
    if s.is_too_old {
        // The other pages get this space from their container.
        return locked::screen(s, &ui).pb(ui.bottom + MARGIN);
    }
    NavigationStack::new("pages", &s.pages)
        .with_cx(cx)
        .page(|page| {
            let (key, title, content) = match page {
                Page::Home => {
                    let content = match &s.me {
                        Me::Unknown => rune::el().w_full().h_full(),
                        Me::Guest | Me::In(_) => home::screen(s, &ui),
                    };
                    ("home".to_owned(), s.tab.title(), content)
                }
                Page::Settings => (
                    "settings-page".to_owned(),
                    "Settings",
                    settings::screen(s, &ui),
                ),
                Page::Diagnostics => (
                    "diagnostics-page".into(),
                    "Diagnostics",
                    crate::screens::diagnostics::screen(s, &ui),
                ),
                Page::Edits => (
                    "edits-page".to_owned(),
                    "My changesets",
                    edits::list(s, &ui),
                ),
                Page::Edit(id) => (
                    format!("edit-page-{id}"),
                    "Changeset",
                    edits::detail(s, &ui, *id),
                ),
                Page::EditMap(id) => (
                    format!("edit-map-page-{id}"),
                    "Map",
                    edits::full_map(s, &ui, *id),
                ),
                Page::Stale => (
                    "stale-page".to_owned(),
                    "Places to update",
                    stale::screen(s, &ui),
                ),
                Page::Removal => (
                    "removal-page".to_owned(),
                    "Remove this place",
                    removal::screen(s, &ui),
                ),
                Page::Photo { walk_id, ticket_id } => (
                    format!("photo-page-{ticket_id}"),
                    if walk_id == WITHOUT_PHOTO {
                        "Edit place"
                    } else {
                        "Photo"
                    },
                    photo::screen(s, &ui, walk_id, ticket_id),
                ),
                Page::Map { ticket_id } => (
                    format!("map-page-{ticket_id}"),
                    "Map",
                    map::screen(s, &ui, ticket_id),
                ),
                Page::Picture { sha256 } => (
                    format!("picture-page-{sha256}"),
                    "Photo",
                    picture::screen(s, &ui, sha256),
                ),
            };
            // The map lies below the clock.
            let top = if matches!(page, Page::Map { .. } | Page::EditMap(_) | Page::Stale) {
                0.0
            } else {
                ui.top
            };
            // This replaces what a page sets above and below its outermost element, so pages have such
            // space further inside.
            NavigationPage::new(key, title, content.pt(top).pb(ui.keyboard))
                .hide_bar(true)
                .background(ui.theme.bg)
        })
        .bind(|s: &mut State| &mut s.pages)
        .on_pop(|s: &mut State, page, _| s.left(page))
        .build(&ui.kit)
}

/// Private folders for waiting photos and for the cache.
fn folders() -> (PathBuf, PathBuf) {
    #[cfg(target_os = "android")]
    if let Some(folders) = rune::android::files_dir().zip(rune::android::cache_dir()) {
        return folders;
    }
    match rune::dirs::AppDirs::new("pinhole") {
        Some(dirs) => (dirs.data().to_owned(), dirs.cache().to_owned()),
        None => ("pinhole".into(), "pinhole/cache".into()),
    }
}

pub fn start() {
    let mut spec = AppSpec::new(APP_NAME, (390.0, 844.0), || unreachable!(), view);
    spec.setup = Some(|s: &mut State, waker| {
        let images = ImageCache::new(waker);
        s.example = Some(images.load(example::SMALL.to_vec()));
        s.images = Some(images);
        if let Some((commands, handle)) = s.start.take() {
            let (files, cache) = folders();
            #[cfg(not(target_os = "android"))]
            crate::diagnostics::start(&files);
            let tell = Arc::new(move |news| {
                handle.update(move |s, tx| s.hear(news, tx));
            });
            let credentials = Credentials::system();
            let osm = Site::of_this_app();
            let home = Home {
                permits: Arc::new(Permits::new(osm.clone(), credentials.clone(), &files)),
                osm,
                address: server::AI.into(),
                atlas: Arc::new(Atlas::new(server::AI, &files)),
                connection: Arc::default(),
                files,
                cache,
                chatgpt: Arc::new(ChatGpt::of_this_app(credentials.clone())),
                credentials,
                tell,
                transfer: Arc::clone(&background::OURS),
            };
            std::thread::spawn(move || Worker::run(home, &commands));
        }
    });
    spec.poll = Some(|s: &mut State, _, tx: &mut Tx| s.poll(tx.clock(), tx));
    let app = App::new(spec);
    let handle = app.handle();
    app.init(move || State::new(handle))
        .on_open_url(|s: &mut State, link, _| s.returned(link))
        .on_visibility(|s: &mut State, visible, _| {
            if visible {
                // It may have changed in Android's settings.
                s.can_ask = notifications::can_ask();
            } else {
                s.release();
            }
            crate::diagnostics::record(crate::diagnostics::Event::Visibility { visible });
            s.send(Command::Visible(visible));
        })
        .run();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use chrono::NaiveDate;
    use pinhole_core::data::{
        Action, Area, Change, Cover, Day, EditSource, Fact, HoursRule, Interval, Owner, Photo,
        Places, ReadingState, Replaced, Suggestion, TicketPlace, Turn,
        address::{Building, Houses, spot},
    };
    use rune::{
        Env, Runtime, TouchPhase,
        a11y::{Action as Press, Role, Toggled},
    };

    use super::*;
    use crate::chatgpt::{Plan, Stop};
    use crate::edits::{
        Answer, Wish,
        tests::{detail as edit_detail, page as edits_page},
    };
    use crate::location::Fix;
    use crate::stale::{Block, tests::shop};

    const EVENING: &str = "2026-12-24T19:58:03";

    fn accounts(osm_id: i64, name: &str, is_signed_in: bool, has_pinhole: bool) -> News {
        News::Accounts {
            owner: crate::owner::Owner {
                osm_id,
                name: name.into(),
            },
            is_signed_in,
            has_pinhole,
        }
    }

    fn signed(name: &str) -> News {
        accounts(name.len() as i64, name, true, true)
    }

    /// Nothing is connected.
    fn guest() -> News {
        accounts(GUEST, "", false, false)
    }

    /// Everything on this phone.
    fn everything(walks: Vec<WalkDetail>, local: Vec<LocalPhoto>) -> News {
        News::Everything {
            walks,
            local,
            added_to: None,
        }
    }

    fn signed_in(mut state: State) -> State {
        state.me = Me::In("anna".into());
        state.osm_id = 4;
        state.is_signed_in = true;
        state.has_pinhole = true;
        state.knows_publishing = true;
        state
    }

    fn runtime() -> Runtime<State> {
        runtime_of((390.0, 844.0))
    }

    fn runtime_of(size: (f32, f32)) -> Runtime<State> {
        let app = App::new(AppSpec::new("test", size, || unreachable!(), view));
        let env = Env {
            system_dark: false,
            scale: 2.0,
        };
        let mut rt = Runtime::new(signed_in(State::new(app.handle())), view, size, env);
        rt.frame(0.0);
        rt
    }

    fn walk(id: &str, photos: u32) -> Walk {
        let cover = |n| Cover {
            id: format!("id-{n}"),
            sha256: format!("{id}{n}"),
            captured_local: Some(EVENING.into()),
        };
        Walk {
            id: id.into(),
            title: None,
            created_at: "2026-12-24T19:00:00.000Z".into(),
            first_captured_local: Some(EVENING.into()),
            photo_count: photos,
            unread_count: 0,
            to_check_count: 0,
            ready_count: 0,
            sending_count: 0,
            sent_count: 0,
            covers: (0..photos.min(6)).map(cover).collect(),
        }
    }

    fn detail(id: &str, photos: u32) -> WalkDetail {
        let ticket = |n| Ticket {
            id: format!("t{n}"),
            state: TicketState::Working,
            revision: 1,
            location: Some(Location { lat: 1.0, lon: 2.0 }),
            photos: vec![Photo {
                id: format!("id-{n}"),
                sha256: format!("{id}{n}"),
                width: 3,
                height: 4,
                captured_local: Some(EVENING.into()),
                captured_offset: None,
                read_by: Some("m".into()),
            }],
            reading: ReadingState::Waiting,
            turn: Turn::None,
            problem: None,
            problem_is_error: false,
            facts: vec![],
            stuck: false,
            suggestion: None,
            place: None,
            changes: vec![],
            map_url: None,
            is_example: false,
        };
        WalkDetail {
            walk: walk(id, photos),
            tickets: (0..photos).map(ticket).collect(),
        }
    }

    fn local(walk_id: &str, n: u32) -> LocalPhoto {
        LocalPhoto {
            walk_id: walk_id.into(),
            sha256: format!("{walk_id}{n}"),
            captured_local: Some(EVENING.into()),
        }
    }

    fn tell(rt: &mut Runtime<State>, news: News) {
        if let News::Everything { walks, .. } = &news {
            // Usually, the pictures are there as well.
            let tickets = walks.iter().flat_map(|detail| &detail.tickets);
            for photo in tickets.flat_map(|ticket| &ticket.photos) {
                rt.state.here.any.insert(photo.sha256.clone());
                rt.state.here.sharp.insert(photo.sha256.clone());
            }
        }
        rt.update(|s, tx| s.hear(news, tx));
        rt.frame(1.0 / 60.0);
    }

    fn tap(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    fn settle(rt: &mut Runtime<State>) {
        rt.update(|s, tx| {
            let now = tx.clock();
            s.poll(now, tx);
            s.poll(now + 10.0, tx);
        });
        rt.settle_all();
        // People look before they tap.
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// Lets time pass as on the phone.
    fn pass(rt: &mut Runtime<State>, seconds: f64) {
        for _ in 0..(seconds * 60.0) as usize {
            rt.frame(1.0 / 60.0);
            rt.update(|s, tx| {
                s.poll(tx.clock(), tx);
            });
        }
    }

    #[test]
    fn the_first_start_says_what_the_app_is_for() {
        let mut rt = runtime();
        assert!(rt.find("welcome").is_none(), "there may be walks");
        tell(&mut rt, everything(vec![], vec![]));
        rt.frame(0.0);
        assert!(rt.find("welcome").is_some() && rt.find("add").is_some());
    }

    #[test]
    fn the_first_steps_fit_or_scroll_at_every_text_size() {
        for scale in [1.0, 2.0] {
            let mut rt = runtime_of((360.0, 640.0));
            rt.set_safe_area([32.0, 0.0, 20.0, 0.0]);
            rt.set_system_text_scale(scale);
            tell(&mut rt, everything(vec![], vec![]));
            settle(&mut rt);
            rt.update(|_, tx| tx.scroll_to_y("welcome", 1.0e6));
            settle(&mut rt);
            let (words, add) = (ends(&rt, "example"), ends(&rt, "add"));
            assert!(words.1 <= add.0, "{words:?} {add:?} at {scale}");
            // Everyone has to be able to read whose map is behind them.
            let [x, _, width, _] = place_of(&rt, "map-credit");
            assert!(x + width <= place_of(&rt, "add")[0], "at {scale}");
            tap(&mut rt, "map-credit");
            let asked = format!("{:?}", rt.take_url_requests());
            assert!(asked.contains("openstreetmap.org/copyright"), "{asked}");
        }
    }

    #[test]
    fn the_pin_of_the_last_step_is_on_the_office() {
        use crate::screens::home::{MAP_SIZE, OFFICE, PIN_TIP};
        for size in [(360.0, 640.0), (411.0, 914.0), (1280.0, 800.0)] {
            for scale in [0.85, 1.0, 1.3, 2.0] {
                let mut rt = runtime_of(size);
                rt.set_safe_area([32.0, 0.0, 20.0, 0.0]);
                rt.set_system_text_scale(scale);
                tell(&mut rt, everything(vec![], vec![]));
                settle(&mut rt);
                let [x, y, width, height] = place_of(&rt, "town");
                let part = width / MAP_SIZE[0];
                let office = (x + OFFICE[0] * part, y + OFFICE[1] * part);
                let [pin_x, pin_y, pin_width, _] = place_of(&rt, "welcome-pin");
                let tip = (pin_x + pin_width / 2.0, pin_y + PIN_TIP);
                let is_there = (office.0 - tip.0).abs() < 1.0 && (office.1 - tip.1).abs() < 1.0;
                assert!(is_there, "{office:?} {tip:?} at {size:?}, {scale}");
                let fills = x <= 0.0 && y <= 0.0 && x + width >= size.0 && y + height >= size.1;
                assert!(fills, "{x} {y} {width} {height} at {size:?}, {scale}");
            }
        }
    }

    fn device(photos_left: u32) -> Device {
        Device {
            code: "1A2B-3C4D".into(),
            photos_limit: 100,
            photos_left,
        }
    }

    /// Everything that was sent to the worker since the last time, except for wishes for small photos.
    fn commands(rt: &Runtime<State>) -> Vec<Command> {
        let (receiver, _) = rt.state.start.as_ref().unwrap();
        let is_small = |command: &Command| matches!(command, Command::Thumbnails { .. });
        let all = receiver.try_iter();
        all.filter(|command| !is_small(command)).collect()
    }

    /// Opens another list of the home screen.
    fn switch(rt: &mut Runtime<State>, list: usize) {
        tap(rt, "lists");
        settle(rt);
        tap(rt, &format!("list-{list}"));
        settle(rt);
    }

    #[test]
    fn nobody_needs_an_account_until_they_publish() {
        let mut rt = runtime();
        tell(&mut rt, guest());
        tell(&mut rt, server(checkable()));
        settle(&mut rt);
        assert!(rt.find("add").is_some() && rt.find("ticket-t2").is_some());
        tap(&mut rt, "ticket-t2");
        settle(&mut rt);
        tap(&mut rt, "done");
        settle(&mut rt);
        assert_eq!(rt.state.ask, Some(Ask::SignIn("t2".into())));
        assert_eq!(state(&rt, "t2"), TicketState::NeedsReview);
        tap(&mut rt, "confirm");
        let all = commands(&rt);
        assert!(matches!(all.last(), Some(Command::SignIn(Some(id))) if id == "t2"));

        // They come back.
        rt.update(|s, _| s.returned("me.ascrazy.pinhole://openstreetmap?code=a&state=b"));
        settle(&mut rt);
        assert!(rt.find("photo-notice").is_some());
        for trouble in [
            Trouble::Denied,
            Trouble::Expired,
            Trouble::Failed("x".into()),
        ] {
            rt.state.notice = None;
            tell(&mut rt, News::NotSignedIn(trouble));
            settle(&mut rt);
            assert!(rt.find("photo-notice").is_some());
        }

        // With an account, the photo is still there, and now it can be published.
        rt.state.notice = Some(SIGNING_IN.into());
        tell(&mut rt, accounts(4, "anna", true, false));
        settle(&mut rt);
        assert!(on(&rt) == "t2" && rt.find("photo-notice").is_none());
        tap(&mut rt, "done");
        let held = commands(&rt).into_iter().find_map(|command| match command {
            Command::Hold(decided) => Some(decided.osm_id),
            _ => None,
        });
        assert_eq!(held, Some(4));
    }

    #[test]
    fn the_app_goes_on_where_the_mapper_signed_in() {
        // Android has closed it while the browser was open.
        let mut rt = runtime();
        tell(&mut rt, signed("anna"));
        tell(&mut rt, server(checkable()));
        settle(&mut rt);
        tell(&mut rt, News::GoOn("t2".into()));
        settle(&mut rt);
        assert_eq!(on(&rt), "t2");
    }

    #[test]
    fn without_a_permission_everything_stays_where_it_is() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t2");
        settle(&mut rt);
        tell(&mut rt, accounts(4, "anna", false, false));
        settle(&mut rt);
        assert_eq!((on(&rt), rt.state.number_in(Tab::Inbox)), ("t2", 3));
        tap(&mut rt, "done");
        settle(&mut rt);
        assert_eq!(rt.state.ask, Some(Ask::SignIn("t2".into())));
        tap(&mut rt, "cancel");
        settle(&mut rt);
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        // It only says so where it matters.
        assert!(rt.find("sign-in-to-publish").is_none());
        tap(&mut rt, "settings");
        settle(&mut rt);
        assert!(rt.find("sign-in").is_some() && rt.find("open-edits").is_none());
        let heard = rt.accessibility_json().to_string();
        assert!(heard.contains("anna has to sign in again"));
        tap(&mut rt, "settings-back");
        settle(&mut rt);
        let mut waiting = checkable();
        waiting.tickets[2].state = TicketState::Ready;
        waiting.tickets[2].problem = Some(words::NOT_CONNECTED.into());
        waiting.tickets[2].problem_is_error = true;
        tell(&mut rt, server(waiting));
        settle(&mut rt);
        commands(&rt);
        tap(&mut rt, "sign-in-to-publish");
        assert!(matches!(commands(&rt)[..], [Command::SignIn(None)]));
    }

    #[test]
    fn a_blocked_account_leads_to_the_website_and_not_to_signing_in() {
        let mut rt = open_checkable();
        let mut blocked = checkable();
        blocked.tickets[2].state = TicketState::Ready;
        blocked.tickets[2].problem = Some(words::BLOCKED.into());
        blocked.tickets[2].problem_is_error = true;
        tell(&mut rt, server(blocked));
        settle(&mut rt);
        assert!(rt.find("sign-in-to-publish").is_none());
        switch(&mut rt, 1);
        tap(&mut rt, "ticket-t2");
        settle(&mut rt);
        assert!(rt.find("why-blocked").is_some() && rt.find("sign-in-to-send").is_none());
    }

    #[test]
    fn everything_can_be_connected_in_the_settings() {
        let mut rt = runtime();
        tell(&mut rt, guest());
        tell(&mut rt, everything(vec![], vec![]));
        settle(&mut rt);
        tap(&mut rt, "settings");
        settle(&mut rt);
        assert!(rt.find("sign-out").is_none() && rt.find("open-edits").is_none());
        commands(&rt);
        tap(&mut rt, "sign-in");
        assert!(matches!(commands(&rt)[..], [Command::SignIn(None)]));
        // Our own AI says first that photos go there.
        tap(&mut rt, "activate");
        settle(&mut rt);
        assert!(commands(&rt).is_empty());
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert!(matches!(commands(&rt)[..], [Command::Activate]));
        assert_eq!(rt.state.used_ai(), None, "not before it is on");
        // It takes some seconds, in which nobody can do it twice.
        assert!(rt.find("activating").is_some() && rt.find("activate").is_none());
        tell(&mut rt, News::Activating(false));
        tell(&mut rt, News::NotActivated(device::Trouble::Unreachable));
        settle(&mut rt);
        assert!(rt.find("activate").is_some() && rt.find("settings-notice").is_some());
        // Not every phone can. Then there is still ChatGPT.
        tell(&mut rt, News::NotActivated(device::Trouble::NotAccepted));
        settle(&mut rt);
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert_eq!(rt.state.ask, Some(Ask::ConnectPlan(false)));
        tap(&mut rt, "cancel");
        settle(&mut rt);
        tap(&mut rt, "plan-connect");
        settle(&mut rt);
        assert!(rt.find("ask").is_some());
        tap(&mut rt, "confirm");
        settle(&mut rt);
        tell(&mut rt, plan(None));
        assert_eq!(rt.state.used_ai(), Some(Ai::ChatGpt));
    }

    /// Photos that no AI has read, of someone without an AI. The place of the first one is chosen.
    fn open_by_hand() -> Runtime<State> {
        let mut rt = runtime();
        let mut walk = detail("a", 2);
        for ticket in &mut walk.tickets {
            ticket.photos[0].read_by = None;
            ticket.state = TicketState::NeedsChoice;
        }
        walk.tickets[0].state = TicketState::NeedsReview;
        walk.tickets[0].place = Some(TicketPlace {
            answer: PlaceAnswer::Same,
            by_app: false,
            object: Some("node/1".parse().unwrap()),
            location: Some(Location { lat: 1.0, lon: 2.0 }),
            tags: Tags::from([
                ("name".into(), "Tea".into()),
                ("shop".into(), "tea".into()),
                ("contact:phone".into(), "1".into()),
            ]),
            hours: None,
            kind: None,
            replaces: None,
        });
        tell(&mut rt, guest());
        tell(&mut rt, server(walk));
        settle(&mut rt);
        assert_eq!(rt.state.number_in(Tab::Inbox), 2, "nothing waits for an AI");
        assert!(rt.find("panel").is_none());
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        rt
    }

    #[test]
    fn without_an_ai_the_mapper_writes_what_is_on_the_sign() {
        let mut rt = open_by_hand();
        // The map has the number under another key.
        assert!(rt.find("write-opening_hours").is_some() && rt.find("write-phone").is_none());
        reach(&mut rt, "write-opening_hours");
        assert_eq!(rt.state.editing, ["opening_hours"]);
        rt.update(|s, _| s.edits[0].text = "Mo-Fr 9".into());
        tap(&mut rt, "save-edit");
        settle(&mut rt);
        assert!(
            sent(&rt).is_empty() && rt.find("edit-0").is_some(),
            "it can be corrected"
        );
        assert!(
            rt.state
                .notice
                .as_ref()
                .unwrap()
                .contains("not valid opening hours")
        );
        rt.update(|s, _| s.edits[0].text = "Mo-Fr 09:00-17:00".into());
        settle(&mut rt);
        assert!(
            rt.accessibility_json().to_string().contains("9:00–17:00"),
            "what it means"
        );
        tap(&mut rt, "save-edit");
        settle(&mut rt);
        let write = |key: &str, value: &str| {
            Act::Decide(Decide {
                expected_revision: 0,
                key: key.into(),
                decision: Decision::Accepted,
                value: Some(value.into()),
            })
        };
        assert_eq!(sent(&rt), [write("opening_hours", "Mo-Fr 09:00-17:00")]);
        assert!(rt.find("edit-0").is_none() && rt.find("block").is_some());

        // What the map says can be corrected as well.
        reach(&mut rt, "detail-name");
        assert_eq!(rt.state.edits[0].text, "Tea");
        tap(&mut rt, "cancel-edit");
        settle(&mut rt);
        assert!(rt.find("block").is_some() && sent(&rt).is_empty());
        reach(&mut rt, "detail-shop");
        assert!(rt.find("filter").is_some(), "the type has a list");
    }

    #[test]
    fn an_ai_is_offered_beside_the_photo_and_stops_nothing() {
        let mut rt = open_by_hand();
        assert!(rt.find("done").is_some() && rt.find("read-sign").is_some());
        tap(&mut rt, "read-sign");
        settle(&mut rt);
        assert_eq!(rt.state.ask, Some(Ask::Reader("t0".into())));
        tap(&mut rt, "cancel");
        settle(&mut rt);
        commands(&rt);
        tap(&mut rt, "read-sign");
        settle(&mut rt);
        tap(&mut rt, "reader-chatgpt");
        settle(&mut rt);
        // The photo is read once there is a plan, and what that means comes first.
        assert!(matches!(&commands(&rt)[..], [Command::Read(id)] if id == "t0"));
        assert_eq!(rt.state.ask, Some(Ask::ConnectPlan(false)));
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert!(matches!(commands(&rt)[..], [Command::ConnectPlan { .. }]));
        // From then on, a tap is enough.
        tell(&mut rt, plan(None));
        settle(&mut rt);
        tap(&mut rt, "read-sign");
        assert!(matches!(&commands(&rt)[..], [Command::Read(id)] if id == "t0"));
    }

    /// What the photo on the screen says about the AI, and how high that is.
    fn sign(rt: &Runtime<State>) -> (Sign, f32) {
        let sign = rt.state.open_sign().unwrap();
        assert_eq!(heard(rt, "read-sign").label(), Some(sign.words().as_str()));
        (sign, place_of(rt, "read-sign")[3])
    }

    #[test]
    fn a_photo_says_what_happens_with_it_after_asking_for_an_ai() {
        let mut rt = open_by_hand();
        let detail = rt.state.details["a"].clone();
        let mut becomes = |reading, turn, model: Option<&str>| {
            let mut detail = detail.clone();
            let ticket = &mut detail.tickets[0];
            (ticket.reading, ticket.turn) = (reading, turn);
            ticket.photos[0].read_by = model.map(str::to_owned);
            tell(&mut rt, server(detail));
            let [_, _, _, soon] = place_of(&rt, "read-sign");
            settle(&mut rt);
            (soon, sign(&rt))
        };
        use ReadingState::{Done, Reading, Waiting};
        let (_, (offer, large)) = becomes(Waiting, Turn::None, None);
        assert_eq!((offer, large), (Sign::Offer, 44.0));
        // It shrinks, and does not jump.
        let (soon, (next, small)) = becomes(Waiting, Turn::Next, None);
        assert_eq!(next, Sign::Next);
        assert!(small * 2.0 <= large && small < soon, "{soon}, {small}");
        assert_eq!(becomes(Reading, Turn::Next, None).1, (Sign::Reading, small));
        let read = becomes(Done, Turn::None, Some("gpt-6.2-sol")).1;
        assert_eq!(read, (Sign::ReadBy(Ai::ChatGpt), small));
    }

    #[test]
    fn asking_for_an_ai_that_cannot_go_on_says_why() {
        let mut rt = open_by_hand();
        tell(&mut rt, accounts(4, "anna", true, true));
        tell(&mut rt, News::Device(device(0)));
        settle(&mut rt);
        assert_eq!(sign(&rt), (Sign::Paused(Pause::UsedUp), 44.0));
        commands(&rt);
        tap(&mut rt, "read-sign");
        settle(&mut rt);
        assert_eq!(rt.state.ask, Some(Ask::Paused("t0".into())));
        assert!(commands(&rt).is_empty());
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert_eq!(rt.state.ask, Some(Ask::ConnectPlan(false)));
        assert!(matches!(&commands(&rt)[..], [Command::Read(id)] if id == "t0"));
        tap(&mut rt, "cancel");
        settle(&mut rt);

        // A plan that comes second only has to come first.
        tell(&mut rt, plan(None));
        settle(&mut rt);
        tap(&mut rt, "read-sign");
        settle(&mut rt);
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert_eq!(
            (rt.state.used_ai(), &rt.state.ask),
            (Some(Ai::ChatGpt), &None)
        );
        assert_eq!(sign(&rt).0, Sign::Offer);

        // A limit ends by itself, so asking is not in vain.
        let limit = Stop::Limit {
            until: None,
            again_at: 0,
        };
        tell(&mut rt, plan(Some(limit)));
        settle(&mut rt);
        commands(&rt);
        tap(&mut rt, "read-sign");
        assert!(matches!(&commands(&rt)[..], [Command::Read(_)]));
        let mut detail = rt.state.details["a"].clone();
        detail.tickets[0].turn = Turn::Paused;
        tell(&mut rt, server(detail));
        settle(&mut rt);
        assert_eq!(sign(&rt).0, Sign::Paused(Pause::Plan(limit)));
        tap(&mut rt, "read-sign");
        settle(&mut rt);
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert!(rt.state.ask.is_none() && commands(&rt).is_empty());
    }

    #[test]
    fn the_pins_come_first_if_nothing_is_suggested() {
        let mut rt = open_by_hand();
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        assert_eq!(rt.state.draft("t1").placing, None);
        assert!(rt.find("pick-pin").is_some());
    }

    #[test]
    fn an_old_app_leads_to_the_new_one() {
        let mut rt = runtime();
        tell(&mut rt, News::TooOld);
        assert!(rt.find("add").is_none());
        tap(&mut rt, "get-update");
        let asked = format!("{:?}", rt.take_url_requests());
        assert!(asked.contains("/app/"), "{asked}");
    }

    fn newer(is_offered: bool) -> News {
        News::Newer {
            version: "0.2.999".into(),
            is_offered,
        }
    }

    fn updates_answered(rt: &Runtime<State>) -> usize {
        let is_end = |command: &&Command| matches!(command, Command::EndUpdate);
        commands(rt).iter().filter(is_end).count()
    }

    #[test]
    fn a_newer_app_is_offered_in_the_inbox() {
        for (answer, pages) in [("confirm", 1), ("cancel", 0)] {
            let mut rt = runtime();
            tell(&mut rt, newer(true));
            settle(&mut rt);
            tap(&mut rt, answer);
            settle(&mut rt);
            assert!(rt.state.ask.is_none() && rt.find("confirm").is_none());
            assert_eq!(updates_answered(&rt), 1, "{answer}");
            let asked = format!("{:?}", rt.take_url_requests());
            assert_eq!(asked.matches("/app/").count(), pages, "{asked}");
        }
    }

    #[test]
    fn a_newer_app_disturbs_nobody_and_is_in_the_settings() {
        let mut rt = runtime();
        tell(&mut rt, server(read(detail("a", 2))));
        settle(&mut rt);
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        tell(&mut rt, newer(true));
        assert!(rt.state.ask.is_none());
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert!(rt.state.ask.is_none());

        tap(&mut rt, "settings");
        settle(&mut rt);
        rt.update(|_, tx| tx.scroll_to_y("settings-content", 1.0e6));
        settle(&mut rt);
        tap(&mut rt, "update");
        let asked = format!("{:?}", rt.take_url_requests());
        assert!(asked.contains("/app/"), "{asked}");
        // Nobody has answered an offer.
        assert_eq!(updates_answered(&rt), 0);
    }

    #[test]
    fn whoever_comes_back_from_signing_in_goes_on_without_an_offer() {
        let mut rt = runtime();
        tell(&mut rt, newer(true));
        tell(&mut rt, server(read(detail("a", 2))));
        tell(&mut rt, News::GoOn("t1".into()));
        settle(&mut rt);
        assert!(rt.state.ask.is_none() && rt.state.is_open("t1"));
        assert_eq!(updates_answered(&rt), 0);
    }

    /// Where something is on the screen: left, top, width and height.
    fn place_of(rt: &Runtime<State>, key: &str) -> [f32; 4] {
        rt.presented(key).unwrap_or_else(|| panic!("no {key}")).0
    }

    #[test]
    fn nothing_moves_when_a_message_appears() {
        let say = |rt: &mut Runtime<State>| {
            tell(rt, News::Notice("No browser could be opened".into()));
            tell(rt, News::Offline(Some("no route".into())));
            settle(rt);
        };
        // The second one is a small phone.
        for size in [(390.0, 844.0), (360.0, 640.0)] {
            let mut rt = runtime_of(size);
            tell(&mut rt, guest());
            tell(&mut rt, everything(vec![], vec![]));
            settle(&mut rt);
            let page = |rt: &Runtime<State>| ["welcome", "add"].map(|key| place_of(rt, key));
            let before = page(&rt);
            say(&mut rt);
            assert!(rt.find("home-notice").is_some() && rt.find("home-offline").is_some());
            assert_eq!(page(&rt), before);
        }

        let mut rt = runtime();
        tell(&mut rt, News::TooOld);
        settle(&mut rt);
        let page = |rt: &Runtime<State>| ["locked-page", "get-update"].map(|key| place_of(rt, key));
        let before = page(&rt);
        say(&mut rt);
        assert!(rt.find("locked-notice").is_some());
        assert_eq!(page(&rt), before);
    }

    #[test]
    fn the_lowest_button_of_a_page_is_above_androids_buttons() {
        const ANDROID: f32 = 20.0;
        for (news, key) in [
            (guest(), "add"),
            (signed("anna"), "add"),
            (News::TooOld, "get-update"),
        ] {
            let mut rt = runtime();
            rt.set_safe_area([32.0, 0.0, ANDROID, 0.0]);
            tell(&mut rt, news);
            settle(&mut rt);
            let [_, top, _, height] = place_of(&rt, key);
            assert_eq!(844.0 - ANDROID - (top + height), MARGIN, "{key}");
        }
    }

    /// From the lower edge of an element to the edge of the screen, or of the keyboard.
    fn below(rt: &Runtime<State>, key: &str, edge: f32) -> f32 {
        let [_, top, _, height] = place_of(rt, key);
        (edge - top - height).round()
    }

    #[test]
    fn what_floats_has_one_distance_from_the_bottom() {
        let mut rt = open_checkable();
        let held = Held {
            done: unsent(1, "t2", Act::Done),
            before: checkable().tickets[2].clone(),
            since: None,
            left: 4,
        };
        tell(&mut rt, News::Offline(Some("no route".into())));
        settle(&mut rt);
        // On the home screen, messages are above the button, and everything else takes its place.
        let button = place_of(&rt, "add");
        assert_eq!(below(&rt, "add", 844.0), MARGIN);
        let replaces = |rt: &Runtime<State>, key: &str| {
            let [left, _, width, _] = place_of(rt, key);
            assert_eq!(below(rt, key, 844.0), MARGIN, "{key}");
            assert_eq!((left, width), (MARGIN, 390.0 - 2.0 * MARGIN), "{key}");
            assert!(rt.find("add").is_none(), "{key}");
        };
        let line = place_of(&rt, "home-offline");
        assert!(line[1] + line[3] <= button[1] - 8.0);
        rt.update(|s, _| s.held = vec![held]);
        pass(&mut rt, 1.0);
        replaces(&rt, "home-undo-t2");
        rt.update(|s, _| s.held.clear());
        settle(&mut rt);
        tap(&mut rt, "settings");
        settle(&mut rt);
        assert_eq!(below(&rt, "settings-offline", 844.0), MARGIN);
        rt.update(|s, tx| s.open_edits(tx));
        settle(&mut rt);
        assert_eq!(below(&rt, "edits-offline", 844.0), MARGIN);

        // The panel, and what takes its place.
        let mut rt = runtime();
        rt.update(|s, _| {
            s.picked.insert("w".into(), 1);
        });
        settle(&mut rt);
        replaces(&rt, "panel");
        let news = News::Everything {
            walks: vec![],
            local: vec![local("w", 0)],
            added_to: Some("w".into()),
        };
        tell(&mut rt, news);
        let mut all = read(detail("w", 1));
        all.walk.id = "w".into();
        tell(&mut rt, server(all));
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        replaces(&rt, "photos-ready");
    }

    #[test]
    fn the_line_about_the_connection_covers_nothing_for_good() {
        /// What is last on a page is above the line, also when that comes and goes while the page is
        /// scrolled to its end.
        fn check(rt: &mut Runtime<State>, page: &str, scroll: &str, last: &str) {
            tell(rt, News::Offline(None));
            settle(rt);
            rt.update(|_, tx| tx.scroll_to_y(scroll, 1.0e6));
            settle(rt);
            let before = place_of(rt, last);
            tell(rt, News::Offline(Some("no route".into())));
            settle(rt);
            let line = place_of(rt, &format!("{page}-offline"))[1];
            assert_eq!(place_of(rt, last), before, "{page}");
            let end = before[1] + before[3];
            assert!(end <= line, "{page}: {end} is below {line}");
            // On the home screen, the button is higher than the line, and so is the bar for selected photos,
            // which has two rows with large text.
            let most = if page == "home" { 110.0 } else { 40.0 };
            assert!(
                line - end < most,
                "{page} is scrolled to its end: {end}, {line}"
            );
            tell(rt, News::Offline(None));
            settle(rt);
            assert_eq!(place_of(rt, last), before, "{page}");
        }

        for scale in [1.0, 2.0] {
            let mut rt = runtime();
            rt.set_system_text_scale(scale);
            tell(&mut rt, server(read(detail("w", 36))));
            settle(&mut rt);
            // All were taken at the same time, and "w9" comes after "w35".
            check(&mut rt, "home", "photos-Inbox", "ticket-t9");
            let end = |key: &str| {
                let [_, top, _, height] = place_of(&rt, key);
                top + height
            };
            assert!(end("ticket-t9") <= place_of(&rt, "add")[1]);

            // A small phone, where the settings have to scroll too.
            let mut rt = runtime_of((360.0, 480.0));
            rt.set_system_text_scale(scale);
            rt.update(|s, tx| s.open_settings(tx));
            settle(&mut rt);
            check(&mut rt, "settings", "settings-content", "about-the-map");
            rt.update(|s, tx| s.open_edits(tx));
            let page = Answer::Edits(Ok(edits_page((1..=20).rev(), None)));
            tell(&mut rt, News::Edits(Wish::Newest, page));
            settle(&mut rt);
            check(&mut rt, "edits", "edits-list", "edit-1");
            rt.update(|s, tx| s.open_edit(1, tx));
            let answer = Answer::Detail(Ok(Box::new(edit_detail(1))));
            tell(&mut rt, News::Edits(Wish::Detail(1), answer));
            settle(&mut rt);
            check(&mut rt, "edit", "edit-content-1", "object-node/1");
        }
    }

    #[test]
    fn the_main_button_stays_in_its_place_through_all_steps() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        let ticket = rt.state.any_ticket("t0").unwrap().clone();
        let steps = crate::review::steps(&ticket, &rt.state.draft("t0"));
        assert!(steps.len() > 1);
        for step in steps {
            rt.update(|s, tx| s.open_step(&step.id, tx));
            settle(&mut rt);
            assert_eq!(below(&rt, "last-row", 844.0), MARGIN, "{}", step.id);
        }
        rt.update(|s, tx| s.open_step("name", tx));
        settle(&mut rt);
        tap(&mut rt, "edit");
        settle(&mut rt);
        assert_eq!(below(&rt, "save-edit", 844.0), MARGIN);
        // The keyboard leaves little room.
        rt.set_keyboard_inset(300.0);
        settle(&mut rt);
        assert_eq!(below(&rt, "save-edit", 544.0), 8.0);
    }

    #[test]
    fn the_place_its_tags_and_the_button_scroll_as_one_block() {
        // The second one is too low for all of it.
        for (height, scrolls) in [(844.0, false), (560.0, true)] {
            let mut rt = runtime_of((390.0, height));
            tell(&mut rt, server(checkable()));
            settle(&mut rt);
            reach(&mut rt, "ticket-t0");
            let photo = ends(&rt, "viewer");
            assert_eq!(ends(&rt, "place").0, photo.1 + 8.0);
            assert_eq!(ends(&rt, "card").0, ends(&rt, "place").0);
            assert_eq!(ends(&rt, "card").1 > height, scrolls);
            rt.update(|_, tx| tx.scroll_to_y("area-t0-all", 1.0e6));
            settle(&mut rt);
            assert_eq!(ends(&rt, "viewer"), photo, "the photo stays");
            assert_eq!(
                ends(&rt, "area-t0-all").0,
                photo.1 + 8.0,
                "and so does the gap"
            );
            assert_eq!(ends(&rt, "last-row").1, ends(&rt, "card").1 - 8.0);
            if scrolls {
                assert_eq!(below(&rt, "card", height), MARGIN);
                assert!(ends(&rt, "card").0 < photo.1);
            }
        }

        // Without a button, the block ends after its words. With one, it is the same for a sent photo.
        let mut rt = open_checkable();
        open_last(&mut rt);
        let mut gone = checkable();
        gone.tickets[2].state = TicketState::Ready;
        tell(&mut rt, server(gone.clone()));
        settle(&mut rt);
        assert!(rt.find("last-row").is_none());
        gone.tickets[2].state = TicketState::Sent;
        gone.tickets[2].map_url = Some("https://www.openstreetmap.org/node/1".into());
        tell(&mut rt, server(gone));
        settle(&mut rt);
        assert_eq!(ends(&rt, "open-map").1, ends(&rt, "card").1 - 8.0);
    }

    #[test]
    fn disconnecting_and_deleting_always_ask() {
        let mut rt = runtime();
        let mut walk = checkable();
        walk.tickets[2].state = TicketState::Ready;
        tell(&mut rt, server(walk));
        tell(&mut rt, News::Device(device(42)));
        settle(&mut rt);
        tap(&mut rt, "settings");
        settle(&mut rt);
        assert!(rt.find("budget").is_some() && rt.find("sign-in").is_none());
        commands(&rt);
        let mut asks = |key: &str, words: &str| {
            reach(&mut rt, key);
            settle(&mut rt);
            let heard = rt.accessibility_json().to_string();
            assert!(heard.contains(words), "{key}: {heard}");
            tap(&mut rt, "cancel");
            settle(&mut rt);
            assert!(rt.find("ask").is_none() && commands(&rt).is_empty());
            reach(&mut rt, key);
            settle(&mut rt);
            tap(&mut rt, "confirm");
            settle(&mut rt);
            commands(&rt)
        };
        // An edit that waits exists nowhere else.
        let waits = "1 place is not sent yet. It waits until you sign in again. Your photos and places stay";
        assert!(matches!(asks("sign-out", waits)[..], [Command::SignOut]));
        let kept = "It keeps only a code for this phone and how much was used";
        assert!(matches!(
            asks("deactivate", kept)[..],
            [Command::Deactivate]
        ));
        let lost = "1 place is not sent yet, and never will be.";
        assert!(matches!(asks("delete-all", lost)[..], [Command::DeleteAll]));
    }

    #[test]
    fn photos_stay_whoever_is_connected() {
        let mut rt = open_checkable();
        tell(&mut rt, News::Device(device(42)));
        tap(&mut rt, "ticket-t2");
        settle(&mut rt);
        for who in [guest(), signed("tom"), accounts(4, "anna", true, true)] {
            tell(&mut rt, who);
            settle(&mut rt);
            assert_eq!((on(&rt), rt.state.number_in(Tab::Inbox)), ("t2", 3));
        }
        assert_eq!((rt.state.osm_id, rt.state.has_pinhole), (4, true));
    }

    #[test]
    fn after_deleting_everything_the_settings_and_connections_are_still_there() {
        let mut rt = open_checkable();
        tell(&mut rt, News::Device(device(42)));
        tell(&mut rt, plan(None));
        tap(&mut rt, "settings");
        settle(&mut rt);
        tell(&mut rt, News::Deleted);
        settle(&mut rt);
        assert!(rt.find("settings-content").is_some() && rt.find("settings-notice").is_some());
        assert!(rt.find("openstreetmap").is_some() && rt.find("plan-account").is_some());
        assert!(rt.find("budget").is_some());
        assert_eq!(rt.state.all_tickets().count(), 0);
        tell(&mut rt, everything(vec![], vec![]));
        tap(&mut rt, "settings-back");
        settle(&mut rt);
        assert!(rt.find("welcome").is_some());
    }

    #[test]
    fn what_somebody_else_published_can_be_taken_back() {
        let mut rt = open_checkable();
        let mut waiting = checkable();
        waiting.tickets[2].state = TicketState::Ready;
        waiting.tickets[2].problem = Some(words::other_account(Some("tom")));
        waiting.tickets[2].problem_is_error = true;
        tell(&mut rt, server(waiting));
        settle(&mut rt);
        // Signing in would not help whoever is here now.
        assert!(rt.find("sign-in-to-publish").is_none());
        tap(&mut rt, "settings");
        settle(&mut rt);
        assert!(rt.find("waits-for-others").is_some());
        tap(&mut rt, "settings-back");
        settle(&mut rt);
        switch(&mut rt, 1);
        tap(&mut rt, "ticket-t2");
        settle(&mut rt);
        commands(&rt);
        tap(&mut rt, "take-back");
        let all = commands(&rt);
        assert!(matches!(&all[..], [Command::Act(decided)] if decided.act == Act::TakeBack));
        assert!(rt.state.is_saving("t2"));
    }

    #[test]
    fn a_double_tap_does_not_answer_the_question_that_it_opens() {
        for ask in [Ask::SignOut, Ask::DeleteAll] {
            let mut rt = runtime();
            tell(&mut rt, signed("anna"));
            settle(&mut rt);
            tap(&mut rt, "settings");
            settle(&mut rt);
            commands(&rt);
            rt.update(|s, _| s.ask(ask.clone()));
            pass(&mut rt, 0.1);
            rt.update(|s, tx| s.confirm(&ask, tx));
            rt.update(|s, tx| s.decline(tx));
            assert_eq!(rt.state.ask, Some(ask.clone()));
            assert!(commands(&rt).is_empty());
            pass(&mut rt, 0.5);
            rt.update(|s, tx| s.confirm(&ask, tx));
            assert_eq!((&rt.state.ask, commands(&rt).len()), (&None, 1));
        }
    }

    #[test]
    fn the_panel_explains_that_the_free_photos_are_used_up() {
        let mut rt = runtime();
        let says = |device, detail, rt: &mut Runtime<State>| {
            tell(rt, server(detail));
            tell(rt, News::Device(device));
            settle(rt);
            settle(rt);
        };
        says(device(1), detail("a", 3), &mut rt);
        assert!(rt.find("panel").is_some() && rt.find("limit").is_none());
        // One is read, and the others can be checked by hand.
        let all = || {
            let mut all = paused("a", 3);
            all.tickets[0].turn = Turn::None;
            all.tickets[0].reading = ReadingState::Done;
            all
        };
        says(device(0), all(), &mut rt);
        assert!(rt.find("limit").is_some() && rt.find("add").is_none());
        assert_eq!(rt.state.number_in(Tab::Inbox), 3);
        let heard = rt.accessibility_json().to_string();
        assert!(heard.contains("1 photo read, 2 not"), "{heard}");
        commands(&rt);
        tap(&mut rt, "pause-way");
        settle(&mut rt);
        assert_eq!(rt.state.ask, Some(Ask::ConnectPlan(false)));
        tap(&mut rt, "cancel");
        settle(&mut rt);
        // Whoever knows it does not hear it again, also about new photos.
        tap(&mut rt, "pause-ok");
        settle(&mut rt);
        assert!(rt.find("panel").is_none() && rt.find("add").is_some());
        says(device(0), paused("a", 4), &mut rt);
        assert!(rt.find("limit").is_none());
        // Another reason is news.
        tell(&mut rt, News::Failing(Some("It is down.".into())));
        settle(&mut rt);
        settle(&mut rt);
        assert!(rt.find("limit").is_some() && rt.find("pause-way").is_none());
    }

    /// Photos that the AI does not get to for now.
    fn paused(id: &str, photos: u32) -> WalkDetail {
        let mut detail = detail(id, photos);
        for ticket in &mut detail.tickets {
            ticket.state = TicketState::NeedsChoice;
            ticket.turn = Turn::Paused;
            ticket.photos[0].read_by = None;
        }
        detail
    }

    fn plan(stop: Option<Stop>) -> News {
        News::Plan(chatgpt::View {
            plan: Some(Plan {
                email: "anna@example.org".into(),
                account_id: "user-1".into(),
                stop,
                is_unreachable: false,
            }),
            ..chatgpt::View::default()
        })
    }

    /// The settings, as after opening them.
    fn open_settings() -> Runtime<State> {
        let mut rt = runtime();
        tell(&mut rt, everything(vec![], vec![]));
        tell(&mut rt, News::Device(device(5)));
        settle(&mut rt);
        tap(&mut rt, "settings");
        settle(&mut rt);
        commands(&rt);
        rt
    }

    #[test]
    fn a_plan_can_be_connected_and_disconnected() {
        let mut rt = open_settings();
        assert!(rt.find("budget").is_some() && rt.find("ai-use-first").is_none());
        // It says first what that means.
        tap(&mut rt, "plan-connect");
        settle(&mut rt);
        assert!(rt.find("ask").is_some() && commands(&rt).is_empty());
        tap(&mut rt, "confirm");
        settle(&mut rt);
        let connect = commands(&rt);
        assert!(matches!(
            connect[..],
            [Command::ConnectPlan { another: false }]
        ));

        let waiting = chatgpt::View {
            is_connecting: true,
            ..chatgpt::View::default()
        };
        tell(&mut rt, News::Plan(waiting));
        settle(&mut rt);
        assert!(rt.find("plan-connect").is_none());
        tap(&mut rt, "plan-give-up");
        assert!(matches!(commands(&rt)[..], [Command::GiveUpPlan]));
        // The browser opens the app again, which is no answer to anything else.
        rt.update(|s, _| s.returned(chatgpt::sign_in::BACK));
        assert!(commands(&rt).is_empty());

        tell(&mut rt, plan(None));
        settle(&mut rt);
        assert!(rt.find("plan-account").is_some() && rt.find("plan-stop").is_none());
        reach(&mut rt, "plan-usage");
        let asked = format!("{:?}", rt.take_url_requests());
        assert!(asked.contains("chatgpt.com/settings/usage"), "{asked}");
        reach(&mut rt, "plan-disconnect");
        settle(&mut rt);
        assert!(commands(&rt).is_empty());
        tap(&mut rt, "confirm");
        assert!(matches!(commands(&rt)[..], [Command::DisconnectPlan]));

        tell(&mut rt, plan(Some(Stop::Ended)));
        settle(&mut rt);
        assert!(rt.find("plan-stop").is_some() && rt.find("plan-connect").is_some());
        tell(&mut rt, plan(Some(Stop::NotAllowed)));
        settle(&mut rt);
        reach(&mut rt, "plan-try-again");
        assert!(matches!(commands(&rt)[..], [Command::TryPlanAgain]));

        // It has nothing to do with who publishes.
        let before = rt.state.plan.clone();
        tell(&mut rt, guest());
        assert_eq!(rt.state.plan, before);
    }

    #[test]
    fn the_account_id_has_one_line_and_is_copied_as_a_whole() {
        let long = "someoneXqT7GlPFrw4mn8kZvC3YKhELVDB2u6no5CJy";
        let with_id = |id: &str| {
            let News::Plan(mut view) = plan(None) else {
                unreachable!()
            };
            view.plan.as_mut().unwrap().account_id = id.into();
            News::Plan(view)
        };
        let mut rt = open_settings();
        tell(&mut rt, with_id("short"));
        settle(&mut rt);
        let height = place_of(&rt, "account-id")[3];
        tell(&mut rt, with_id(long));
        settle(&mut rt);
        assert_eq!(place_of(&rt, "account-id")[3], height);

        tap(&mut rt, "account-id");
        let write = rt.take_copy_request().unwrap();
        assert_eq!(&*write, long);
        assert!(rt.find("toast").is_none(), "it is not copied yet");
        assert!(rt.complete_copy(write.id().unwrap(), Ok(())));
        pass(&mut rt, 1.0);
        assert_eq!(below(&rt, "toast", 844.0), settings::ABOVE_CLIPBOARD);
        pass(&mut rt, TOLD);
        assert!(rt.find("toast").is_none() && !rt.state.has_copied());

        // It never says so if that is not true.
        tap(&mut rt, "account-id");
        let write = rt.take_copy_request().unwrap();
        let failed = Err(CopyError::Failed("no".into()));
        assert!(rt.complete_copy(write.id().unwrap(), failed));
        pass(&mut rt, 1.0);
        assert!(rt.find("toast").is_none() && rt.state.notice.is_some());
    }

    #[test]
    fn the_mapper_chooses_which_ai_comes_first() {
        let mut rt = open_settings();
        tell(&mut rt, plan(None));
        settle(&mut rt);
        let is_above =
            |rt: &Runtime<State>| place_of(rt, "ai-pinhole")[1] < place_of(rt, "ai-chatgpt")[1];
        assert!(is_above(&rt));
        tap(&mut rt, "ai-use-first");
        settle(&mut rt);
        assert!(!is_above(&rt));
        assert_eq!(rt.state.used_ai(), Some(Ai::ChatGpt));
        tap(&mut rt, "ai-use-first");
        settle(&mut rt);
        assert_eq!(rt.state.used_ai(), Some(Ai::Pinhole));
        assert_eq!(commands(&rt).len(), 2);

        // With only one, there is no order.
        tell(&mut rt, accounts(4, "anna", true, false));
        settle(&mut rt);
        assert!(rt.find("ai-use-first").is_none() && rt.find("budget").is_none());
        assert_eq!(rt.state.used_ai(), Some(Ai::ChatGpt));
        tell(&mut rt, News::Plan(chatgpt::View::default()));
        settle(&mut rt);
        assert_eq!(rt.state.used_ai(), None);
    }

    #[test]
    fn the_panel_says_what_is_wrong_with_the_ai_in_use() {
        let mut rt = runtime();
        let first = |first| News::Ai(Choice { first });
        let detail = detail("a", 2);
        tell(&mut rt, plan(None));
        tell(&mut rt, first(Ai::ChatGpt));
        tell(&mut rt, server(detail));
        // Our budget is used up, but nobody uses it.
        tell(&mut rt, News::Device(device(0)));
        settle(&mut rt);
        settle(&mut rt);
        assert!(rt.find("panel").is_some() && rt.find("limit").is_none());
        let limit = Stop::Limit {
            until: None,
            again_at: 0,
        };
        for stop in [limit, Stop::Ended, Stop::NotAllowed, Stop::Unsupported] {
            tell(&mut rt, plan(Some(stop)));
            tell(&mut rt, server(paused("a", 2)));
            settle(&mut rt);
            assert!(rt.find("limit").is_some(), "{stop:?}");
        }
        // Nobody needs the plan if another one comes first.
        tell(&mut rt, first(Ai::Pinhole));
        assert_eq!(rt.state.used_ai(), Some(Ai::Pinhole));
    }

    #[test]
    fn the_panel_says_why_photos_wait() {
        let mut rt = runtime();
        let server_says = |problem: Option<&str>, reading, rt: &mut Runtime<State>| {
            let mut detail = detail("a", 2);
            for ticket in &mut detail.tickets {
                ticket.problem = problem.map(str::to_owned);
                ticket.reading = reading;
            }
            tell(rt, server(detail));
            settle(rt);
        };
        let cap = Some("The AI service has reached its spending limit.");
        server_says(cap, ReadingState::Waiting, &mut rt);
        settle(&mut rt);
        assert!(rt.find("limit").is_some());
        // It is tried again, so the old reason does not count now.
        server_says(cap, ReadingState::Reading, &mut rt);
        assert!(rt.find("limit").is_none());
        // Nor does it hide the offer.
        (rt.state.may_offer, rt.state.can_ask) = (true, true);
        server_says(cap, ReadingState::Reading, &mut rt);
        assert!(rt.find("offer").is_some());
        server_says(cap, ReadingState::Waiting, &mut rt);
        assert!(rt.find("limit").is_some() && rt.find("offer").is_none());
        rt.state.only_in_front = true;
        server_says(None, ReadingState::Reading, &mut rt);
        assert!(rt.find("limit").is_some());
    }

    /// Two photos are read, on a phone that has not offered yet to show the progress.
    fn open_offer() -> Runtime<State> {
        let mut rt = runtime();
        (rt.state.may_offer, rt.state.can_ask) = (true, true);
        tell(&mut rt, server(detail("a", 2)));
        settle(&mut rt);
        rt
    }

    fn offers_ended(rt: &Runtime<State>) -> usize {
        let is_end = |command: &&Command| matches!(command, Command::EndOffer);
        commands(rt).iter().filter(is_end).count()
    }

    #[test]
    fn the_panel_offers_to_show_the_progress_until_there_is_an_answer() {
        for answer in ["offer-yes", "offer-no"] {
            let mut rt = open_offer();
            assert_eq!(offers_ended(&rt), 0);
            for (key, words) in [
                ("offer-yes", "Show progress when you leave the app"),
                ("offer-no", "No, don't show progress"),
            ] {
                let node = heard(&rt, key);
                assert_eq!((node.role(), node.label()), (Role::Button, Some(words)));
            }
            tap(&mut rt, answer);
            settle(&mut rt);
            assert!(rt.find("offer").is_none() && rt.find("panel").is_some());
            assert_eq!(*rt.state.pages.top(), Page::Home, "{answer}");
            assert_eq!(offers_ended(&rt), 1, "{answer}");
            // Not for whoever signs in next either.
            tell(&mut rt, guest());
            tell(&mut rt, signed("tom"));
            tell(&mut rt, server(detail("b", 2)));
            settle(&mut rt);
            assert!(rt.find("panel").is_some() && rt.find("offer").is_none());
        }
    }

    #[test]
    fn an_offer_that_is_left_alone_goes_with_its_photos() {
        let mut rt = open_offer();
        assert!(rt.find("offer").is_some());
        assert_eq!(offers_ended(&rt), 0);
        tell(&mut rt, server(read(detail("a", 2))));
        assert_eq!(offers_ended(&rt), 1);
        settle(&mut rt);
        tell(&mut rt, server(detail("b", 2)));
        settle(&mut rt);
        assert!(rt.find("panel").is_some() && rt.find("offer").is_none());
    }

    #[test]
    fn nothing_is_offered_where_it_is_of_no_use() {
        // Android has the answer already, or stops the app behind others.
        let useless: [fn(&mut State); 2] = [|s| s.can_ask = false, |s| s.only_in_front = true];
        for change in useless {
            let mut rt = open_offer();
            rt.update(|s, _| change(s));
            settle(&mut rt);
            assert!(rt.find("panel").is_some() && rt.find("offer").is_none());
        }
        // Something is more important. The offer waits, also if these photos are ready before it.
        let mut rt = runtime();
        (rt.state.may_offer, rt.state.can_ask) = (true, true);
        rt.state.device = Some(device(0));
        tell(&mut rt, server(paused("a", 2)));
        settle(&mut rt);
        assert!(rt.find("limit").is_some() && rt.find("offer").is_none());
        tell(&mut rt, server(read(detail("a", 2))));
        settle(&mut rt);
        assert_eq!(offers_ended(&rt), 0);
        rt.state.device = Some(device(5));
        tell(&mut rt, server(detail("b", 2)));
        settle(&mut rt);
        assert!(rt.find("offer").is_some());
    }

    #[test]
    fn the_offer_fits_and_covers_no_photo_for_good() {
        for scale in [1.0, 1.3, 2.0] {
            let mut rt = runtime_of((360.0, 640.0));
            rt.set_system_text_scale(scale);
            (rt.state.may_offer, rt.state.can_ask) = (true, true);
            tell(&mut rt, server(detail("w", 36)));
            settle(&mut rt);
            let [_, top, _, height] = place_of(&rt, "panel");
            assert!(top > place_of(&rt, "lists")[1] + 44.0, "{scale}");
            for key in ["offer-yes", "offer-no"] {
                let [_, y, width, high] = place_of(&rt, key);
                assert!(width >= 44.0 && high >= 48.0, "{key} at {scale}");
                assert!(y + high <= top + height, "{key} at {scale}");
            }
            rt.update(|_, tx| tx.scroll_to_y("photos-Inbox", 1.0e6));
            settle(&mut rt);
            let [_, last, _, side] = place_of(&rt, "ticket-t9");
            assert!(last + side <= top, "{scale}: {last} + {side}, {top}");
        }
    }

    #[test]
    fn photos_are_read_aloud_with_what_tells_them_apart() {
        let mut rt = runtime();
        let mut all = read(detail("a", 3));
        all.tickets[0].state = TicketState::Working;
        all.tickets[0].facts.clear();
        all.tickets[0].place = None;
        all.tickets[0].stuck = true;
        all.tickets[0].problem = Some("Too dark.".into());
        tell(&mut rt, server(all));
        settle(&mut rt);
        assert_eq!(heard(&rt, "ticket-t0").label(), Some("No name, Too dark."));
        let second = heard(&rt, "ticket-t1");
        assert!(second.label().unwrap().starts_with("Shop 1, "));
        assert_eq!(
            heard(&rt, "lists").label(),
            Some("Inbox, 3. Show another list")
        );
    }

    /// What a screen reader gets of an element.
    fn heard(rt: &Runtime<State>, key: &str) -> rune::a11y::Node {
        let mut nodes = rt.accessibility_tree().nodes.into_iter();
        let node = nodes.find(|(_, node)| node.author_id() == Some(key));
        node.unwrap_or_else(|| panic!("no {key}")).1
    }

    #[test]
    fn what_is_chosen_can_be_heard() {
        let mut rt = open_checkable();
        let lists = |rt: &mut Runtime<State>| {
            tap(rt, "lists");
            settle(rt);
            ["list-0", "list-1", "list-2"].map(|key| heard(rt, key).toggled())
        };
        let (on, off) = (Some(Toggled::True), Some(Toggled::False));
        assert_eq!(lists(&mut rt), [on, off, off]);
        tap(&mut rt, "list-1");
        settle(&mut rt);
        assert_eq!(lists(&mut rt), [off, on, off]);
        tap(&mut rt, "list-0");
        settle(&mut rt);

        // The place on the map.
        rt.update(|s, tx| s.show_photo("a".into(), "t1".into(), tx));
        settle(&mut rt);
        let pins = |rt: &Runtime<State>| {
            ["dot-node/1", "dot-node/2"].map(|key| heard(rt, key).is_selected())
        };
        assert_eq!(pins(&rt), [Some(true), Some(false)]);
        tap(&mut rt, "dot-node/2");
        settle(&mut rt);
        assert_eq!(pins(&rt), [Some(false), Some(true)]);

        // What is shown on the photo, and which details are shown. A second tap takes both back.
        let mut walk = checkable();
        walk.tickets[0].state = TicketState::Working;
        walk.tickets[2].state = TicketState::Sent;
        tell(&mut rt, server(walk));
        for (ticket, key) in [("t0", "fact-1"), ("t2", "only-unchanged")] {
            rt.update(|s, tx| s.show_photo("a".into(), ticket.into(), tx));
            settle(&mut rt);
            for state in [Toggled::False, Toggled::True, Toggled::False] {
                assert_eq!(heard(&rt, key).toggled(), Some(state), "{key}");
                tap(&mut rt, key);
                settle(&mut rt);
            }
        }
    }

    #[test]
    fn what_cannot_be_used_now_can_be_heard() {
        let is_off = |rt: &Runtime<State>, key: &str, words: &str| {
            let node = heard(rt, key);
            assert_eq!((node.role(), node.label()), (Role::Button, Some(words)));
            // Without the focus, TalkBack skips it.
            let is_off = node.is_disabled() && node.supports_action(Press::Focus);
            is_off && !node.supports_action(Press::Click)
        };
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        assert!(!is_off(&rt, "accept", "Use this place"));
        rt.update(|s, _| s.draft_mut("t1").object = None);
        settle(&mut rt);
        assert!(is_off(&rt, "pick-pin", "Tap a place on the map"));
        tap(&mut rt, "pick-pin");
        assert!(sent(&rt).is_empty());

        tap(&mut rt, "dot-node/2");
        settle(&mut rt);
        tap(&mut rt, "accept");
        settle(&mut rt);
        assert!(is_off(&rt, "saving", "Saving…"));
    }

    #[test]
    fn photos_are_in_their_place_from_picking_to_their_result() {
        let mut rt = runtime();
        rt.update(|s, _| {
            s.picked.insert("w".into(), 4);
        });
        settle(&mut rt);
        assert!(rt.find("panel").is_some() && rt.find("welcome").is_none());
        let photos: Vec<_> = (0..4).map(|n| local("w", n)).collect();
        let on_phone = News::Everything {
            walks: vec![],
            local: photos.clone(),
            added_to: Some("w".into()),
        };
        tell(&mut rt, on_phone);
        settle(&mut rt);
        let places: Vec<_> = (0..4)
            .map(|n| place_of(&rt, &format!("photo-w{n}")))
            .collect();
        assert_eq!(rt.state.number_in(Tab::Inbox), 0, "none can be checked yet");

        // The first two have a result while the others are on their way.
        let news =
            |detail: WalkDetail, local: &[LocalPhoto]| everything(vec![detail], local.to_vec());
        tell(&mut rt, news(read(detail("w", 2)), &photos[2..]));
        settle(&mut rt);
        let keys = ["ticket-t0", "ticket-t1", "photo-w2", "photo-w3"];
        assert_eq!(keys.map(|key| place_of(&rt, key)).to_vec(), places);
        assert_eq!(rt.state.number_in(Tab::Inbox), 2);
        assert!(rt.find("panel").is_some() && rt.find("photos-ready").is_none());

        // The good news goes away by itself.
        tell(&mut rt, news(read(detail("w", 4)), &[]));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("photos-ready").is_some());
        let keys = ["ticket-t0", "ticket-t1", "ticket-t2", "ticket-t3"];
        assert_eq!(keys.map(|key| place_of(&rt, key)).to_vec(), places);
        settle(&mut rt);
        assert!(rt.find("photos-ready").is_none() && rt.find("panel").is_none());
    }

    /// Three new photos, next to others with a result.
    fn open_with_new() -> (Runtime<State>, WalkDetail) {
        let mut rt = runtime();
        let mut old = checkable();
        // Enough for some of them to be below the panel.
        for n in 0..24 {
            let mut more = old.tickets[0].clone();
            more.id = format!("more{n}");
            old.tickets.push(more);
        }
        for (n, ticket) in old.tickets.iter_mut().enumerate() {
            ticket.photos[0].sha256 = format!("old{n:02}");
        }
        let news = everything(vec![old.clone()], (0..3).map(|n| local("a", n)).collect());
        tell(&mut rt, news);
        settle(&mut rt);
        (rt, old)
    }

    #[test]
    fn a_tap_on_the_panel_does_not_reach_the_photo_below() {
        let (mut rt, _) = open_with_new();
        let [left, top, width, height] = place_of(&rt, "panel");
        let is_below = |n| {
            let place = rt.presented(&format!("ticket-more{n}"));
            place.is_some_and(|([_, y, _, h], ..)| y < top + height && y + h > top)
        };
        assert!((0..24).any(is_below), "a tap could reach a photo below");
        let middle = left + width / 2.0;
        for (x, y) in [
            (left + 2.0, top + height / 2.0),
            (middle, top + 4.0),
            (middle, top + height - 4.0),
            rt.find("panel-bar").unwrap(),
        ] {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(&mut rt);
            assert_eq!(*rt.state.pages.top(), Page::Home, "{x}, {y}");
        }
        // Nobody hears of a button that does nothing.
        let bar = heard(&rt, "panel-bar");
        assert_eq!(bar.role(), Role::ProgressIndicator);
        assert_eq!(bar.label(), Some("0 of 3 photos ready"));
        let nodes = rt.accessibility_tree().nodes;
        let mut panel = nodes
            .iter()
            .filter(|(_, n)| n.author_id().is_some_and(|key| key.starts_with("panel")));
        assert!(panel.all(|(_, n)| !n.supports_action(Press::Click)));
    }

    #[test]
    fn long_words_on_the_panel_can_be_scrolled() {
        let mut rt = runtime_of((360.0, 640.0));
        rt.set_system_text_scale(2.0);
        let limit = Stop::Limit {
            until: None,
            again_at: 0,
        };
        tell(&mut rt, plan(Some(limit)));
        tell(&mut rt, News::Ai(Choice { first: Ai::ChatGpt }));
        tell(&mut rt, server(paused("a", 2)));
        settle(&mut rt);
        let [left, top, width, height] = place_of(&rt, "limit");
        let (x, y) = (left + width / 2.0, top + height - 10.0);
        rt.touch(1, TouchPhase::Started, x, y, 10.0);
        for step in 1..=8 {
            let time = 10.0 + f64::from(step) / 60.0;
            rt.touch(1, TouchPhase::Moved, x, y - 10.0 * step as f32, time);
            rt.frame(1.0 / 60.0);
        }
        rt.touch(1, TouchPhase::Ended, x, y - 80.0, 10.2);
        settle(&mut rt);
        assert!(rt.scroll_offset_f64("limit").unwrap().1 > 20.0);
    }

    #[test]
    fn the_panel_about_a_pause_fits_and_covers_no_photo_for_good() {
        for scale in [1.0, 1.3, 2.0] {
            let mut rt = runtime_of((360.0, 640.0));
            rt.set_system_text_scale(scale);
            rt.state.device = Some(device(0));
            tell(&mut rt, server(paused("a", 36)));
            settle(&mut rt);
            let [left, top, width, height] = place_of(&rt, "panel");
            // As far from the bottom as from both sides.
            assert_eq!((left, width), (16.0, 360.0 - 32.0));
            assert!((top + height - (640.0 - 16.0)).abs() < 1.0, "{scale}");
            for key in ["pause-ok", "pause-way"] {
                let [x, y, w, h] = place_of(&rt, key);
                assert!(x >= left && x + w <= left + width, "{scale}: {key}");
                assert!(y >= top && y + h <= top + height, "{scale}: {key}");
            }
            rt.update(|_, tx| tx.scroll_to_y("photos-Inbox", 1.0e6));
            settle(&mut rt);
            let [_, last, _, side] = place_of(&rt, "ticket-t9");
            assert!(last + side <= top, "{scale}: {last} + {side}, {top}");
        }
    }

    #[test]
    fn a_tap_hides_that_all_photos_are_ready() {
        let (mut rt, mut all) = open_with_new();
        let mut new = read(detail("a", 3)).tickets;
        for (n, ticket) in new.iter_mut().enumerate() {
            ticket.id = format!("new{n}");
        }
        all.tickets.extend(new);
        tell(&mut rt, server(all));
        pass(&mut rt, 1.0);
        tap(&mut rt, "photos-ready");
        pass(&mut rt, 1.0);
        assert!(rt.find("photos-ready").is_none() && rt.find("panel").is_none());
        assert_eq!(*rt.state.pages.top(), Page::Home);
    }

    #[test]
    fn the_home_screen_fits_a_small_phone_with_large_text() {
        for scale in [1.0, 2.0] {
            let mut rt = runtime_of((360.0, 640.0));
            rt.set_system_text_scale(scale);
            tell(&mut rt, server(checkable()));
            rt.update(|s, _| {
                s.picked.insert("w".into(), 1);
            });
            tell(&mut rt, News::Notice("Skipped 1 photo added before".into()));
            settle(&mut rt);
            let right = |rt: &Runtime<State>, key: &str| {
                let [left, _, width, _] = place_of(rt, key);
                left + width
            };
            assert!(right(&rt, "lists") <= place_of(&rt, "settings")[0]);
            for key in ["panel", "home-notice"] {
                assert!(right(&rt, key) <= 360.0 - 16.0, "{key} at {scale}");
            }
            let notice = place_of(&rt, "home-notice");
            assert!(notice[1] + notice[3] <= place_of(&rt, "panel")[1]);
            let days = place_of(&rt, "ticket-t0");
            assert!(days[1] + days[3] < place_of(&rt, "home-notice")[1]);
            tap(&mut rt, "lists");
            settle(&mut rt);
            assert!(place_of(&rt, "menu")[1] >= 44.0 && right(&rt, "menu") <= 360.0);
        }
    }

    /// Leaves a finger on something for longer than a tap.
    fn hold(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.pointer_down(x, y);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn selected(rt: &Runtime<State>) -> Vec<&str> {
        rt.state.selected.iter().map(String::as_str).collect()
    }

    #[test]
    fn a_long_tap_begins_a_selection_and_taps_change_it() {
        let mut rt = open_checkable();
        let before = place_of(&rt, "ticket-t1");
        hold(&mut rt, "ticket-t0");
        assert_eq!(selected(&rt), ["t0"]);
        assert_eq!(*rt.state.pages.top(), Page::Home, "it does not open");
        assert!(rt.find("add").is_none() && rt.find("selection").is_some());
        assert_eq!(place_of(&rt, "ticket-t1"), before, "nothing moves");
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        assert_eq!(selected(&rt), ["t0", "t1"]);
        let marks = ["ticket-t0", "ticket-t2"].map(|key| heard(&rt, key).toggled());
        assert_eq!(marks, [Some(Toggled::True), Some(Toggled::False)]);
        // It ends with the last one, and then a tap opens a photo again.
        for key in ["ticket-t0", "ticket-t1"] {
            tap(&mut rt, key);
            settle(&mut rt);
        }
        assert!(rt.find("add").is_some() && rt.find("selection").is_none());
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        assert!(matches!(rt.state.pages.top(), Page::Photo { .. }));
    }

    #[test]
    fn a_selection_ends_with_its_button_or_the_way_back_or_another_list() {
        let mut rt = open_checkable();
        for way in 0..3 {
            hold(&mut rt, "ticket-t0");
            assert!(rt.state.is_selecting());
            match way {
                0 => tap(&mut rt, "stop-selecting"),
                1 => assert!(rt.back_gesture(rune::BackGestureEvent::Committed)),
                _ => switch(&mut rt, 1),
            }
            settle(&mut rt);
            assert!(!rt.state.is_selecting(), "{way}");
            assert_eq!(*rt.state.pages.top(), Page::Home);
        }
        assert_eq!(sent(&rt), []);
    }

    #[test]
    fn selected_photos_are_skipped_together() {
        let mut rt = open_checkable();
        hold(&mut rt, "ticket-t0");
        tap(&mut rt, "ticket-t2");
        settle(&mut rt);
        tap(&mut rt, "skip-selected");
        settle(&mut rt);
        assert_eq!(sent(&rt), [Act::Skip, Act::Skip]);
        assert!(!rt.state.is_selecting() && rt.find("ticket-t0").is_none());
        assert_eq!(rt.state.number_in(Tab::Skipped), 2);
        // There, they can only be deleted.
        switch(&mut rt, 2);
        hold(&mut rt, "ticket-t0");
        assert!(rt.find("skip-selected").is_none() && rt.find("delete-selected").is_some());
    }

    #[test]
    fn selected_photos_are_deleted_together_after_a_question() {
        let mut rt = open_checkable();
        let ask = |rt: &mut Runtime<State>| {
            tap(rt, "delete-selected");
            settle(rt);
        };
        hold(&mut rt, "ticket-t0");
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        ask(&mut rt);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Delete 2 photos?")
        );
        tap(&mut rt, "cancel");
        settle(&mut rt);
        assert_eq!((selected(&rt), sent(&rt)), (vec!["t0", "t1"], vec![]));
        ask(&mut rt);
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert_eq!(sent(&rt), [Act::Remove, Act::Remove]);
        // An older answer does not bring them back.
        tell(&mut rt, server(checkable()));
        settle(&mut rt);
        assert_eq!(rt.state.tickets("a").len(), 1);
        assert!(!rt.state.is_selecting() && rt.find("add").is_some());
    }

    #[test]
    fn only_what_can_be_deleted_stays_selected() {
        let mut rt = open_checkable();
        hold(&mut rt, "ticket-t0");
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        tap(&mut rt, "delete-selected");
        settle(&mut rt);
        let mut news = checkable();
        news.tickets[0].state = TicketState::Ready;
        tell(&mut rt, server(news.clone()));
        assert_eq!(selected(&rt), ["t1"]);
        // The question goes away with the last one.
        news.tickets[1].state = TicketState::Working;
        tell(&mut rt, server(news));
        settle(&mut rt);
        assert!(!rt.state.is_selecting() && rt.state.ask.is_none());
        // It is being read.
        hold(&mut rt, "ticket-t1");
        assert!(!rt.state.is_selecting());
    }

    #[test]
    fn what_is_published_says_that_it_stays_on_the_map() {
        let mut rt = runtime();
        let mut walk = checkable();
        walk.tickets[2].state = TicketState::Sent;
        tell(&mut rt, server(walk));
        settle(&mut rt);
        switch(&mut rt, 1);
        hold(&mut rt, "ticket-t2");
        assert!(rt.find("skip-selected").is_none());
        tap(&mut rt, "delete-selected");
        settle(&mut rt);
        let heard = rt.accessibility_json().to_string();
        assert!(heard.contains("Delete this photo?") && heard.contains("stays on OpenStreetMap"));
    }

    /// Everything that floats makes room, but "Undo" would be too late afterwards.
    #[test]
    fn only_undo_stays_above_a_selection() {
        for scale in [1.0, 2.0] {
            let mut rt = runtime_of((360.0, 640.0));
            rt.set_system_text_scale(scale);
            tell(&mut rt, server(checkable()));
            settle(&mut rt);
            open_last(&mut rt);
            tap(&mut rt, "done");
            pass(&mut rt, 0.6);
            rt.update(|s, tx| {
                while s.pages.entries().len() > 1 {
                    s.back(tx);
                }
                s.picked.insert("w".into(), 1);
            });
            tell(&mut rt, News::Notice("Something".into()));
            pass(&mut rt, 0.6);
            assert!(rt.find("home-notice").is_some() && rt.find("panel").is_some());
            rt.update(|s, tx| s.hold_photo("t0", tx));
            pass(&mut rt, 0.6);
            for key in ["home-notice", "panel", "add"] {
                assert!(rt.find(key).is_none(), "{key}");
            }
            let undo = place_of(&rt, "home-undo-t2");
            let bar = place_of(&rt, "selection");
            assert!(undo[1] + undo[3] <= bar[1] && bar[1] + bar[3] <= 640.0);
            for key in ["skip-selected", "delete-selected"] {
                let [left, top, width, height] = place_of(&rt, key);
                assert!(left >= bar[0] && left + width <= bar[0] + bar[2], "{key}");
                assert!(top >= bar[1] && top + height <= bar[1] + bar[3], "{key}");
            }
            tap(&mut rt, "stop-selecting");
            pass(&mut rt, 0.6);
            assert!(rt.find("home-notice").is_some() && rt.find("panel").is_some());
        }
    }

    #[test]
    fn a_tap_beside_the_lists_only_closes_them() {
        let mut rt = open_checkable();
        assert!(rt.find("list-1").is_none());
        tap(&mut rt, "lists");
        settle(&mut rt);
        assert!(rt.find("list-1").is_some());
        let (x, y) = rt.find("ticket-t2").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
        assert!(rt.find("list-1").is_none());
        assert_eq!(*rt.state.pages.top(), Page::Home);
    }

    /// A walk whose photos were taken at another time, with other IDs.
    fn walk_at(id: &str, time: &str) -> WalkDetail {
        let mut walk = read(detail(id, 2));
        for (n, ticket) in walk.tickets.iter_mut().enumerate() {
            ticket.id = format!("{id}{n}");
            ticket.photos[0].captured_local = Some(time.into());
        }
        walk
    }

    #[test]
    fn photos_of_all_walks_are_listed_by_day_and_checked_in_that_order() {
        let mut rt = runtime();
        let walks = [
            walk_at("old", "2026-12-20T10:00:00"),
            walk_at("evening", "2026-12-24T19:00:00"),
            walk_at("morning", "2026-12-24T09:00:00"),
        ];
        let news = News::Everything {
            walks: walks.to_vec(),
            local: vec![],
            added_to: None,
        };
        tell(&mut rt, news);
        settle(&mut rt);
        let today = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let keys = |rt: &Runtime<State>| -> Vec<_> {
            let lines = rt.state.lines(Tab::Inbox, 3, today);
            lines.iter().map(|line| line.key().to_owned()).collect()
        };
        let all = [
            "day-2026-12-24",
            "shots-2026-12-24-0",
            "shots-2026-12-24-1",
            "day-2026-12-20",
            "shots-2026-12-20-0",
        ];
        assert_eq!(keys(&rt), all);

        // The next photo can be from another walk.
        tap(&mut rt, "ticket-evening0");
        settle(&mut rt);
        for next in ["evening1", "morning0", "morning1", "old0", "old1"] {
            tap(&mut rt, "done");
            settle(&mut rt);
            assert_eq!(on(&rt), next);
        }
        tap(&mut rt, "done");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Home);
        assert!(keys(&rt).is_empty());

        // A walk that was deleted elsewhere is gone here, too.
        tell(&mut rt, server(walks[0].clone()));
        assert_eq!(rt.state.details.len(), 1);
    }

    #[test]
    fn only_photos_near_the_screen_are_fetched() {
        let mut rt = runtime();
        tell(&mut rt, server(read(detail("a", 300))));
        settle(&mut rt);
        let wanted = |rt: &Runtime<State>| -> Vec<String> {
            let (receiver, _) = rt.state.start.as_ref().unwrap();
            let photos = receiver.try_iter().filter_map(|command| match command {
                Command::Thumbnails(photos) => Some(photos),
                _ => None,
            });
            photos.flatten().collect()
        };
        let first = wanted(&rt);
        assert!(first.len() > 20 && first.len() < 100, "{}", first.len());
        rt.update(|_, tx| tx.scroll_to_y("photos-Inbox", 1.0e6));
        settle(&mut rt);
        let last = wanted(&rt);
        assert!(!last.is_empty() && last.len() < 100, "{}", last.len());
        assert!(last.iter().all(|photo| !first.contains(photo)));
    }

    #[test]
    fn a_notice_goes_away_when_tapped() {
        let mut rt = runtime();
        tell(&mut rt, News::Notice("Skipped 1 photo added before".into()));
        tell(&mut rt, News::Offline(Some("no route".into())));
        settle(&mut rt);
        assert!(rt.find("home-offline").is_some());
        tap(&mut rt, "home-notice");
        settle(&mut rt);
        assert!(rt.find("home-notice").is_none());
    }

    fn read(mut detail: WalkDetail) -> WalkDetail {
        for (n, ticket) in detail.tickets.iter_mut().enumerate() {
            let fact = |kind: &str, text: &str, y| Fact {
                id: kind.into(),
                photo_id: String::new(),
                kind: kind.into(),
                text: Some(text.into()),
                hours: None,
                days_guessed: false,
                quote: None,
                owner: Owner::Business,
                certain: true,
                temporary: false,
                area: Some(Area {
                    x: 0.4,
                    y,
                    w: 0.2,
                    h: 0.05,
                }),
            };
            ticket.reading = ReadingState::Done;
            ticket.state = TicketState::NeedsReview;
            ticket.place = Some(TicketPlace {
                answer: PlaceAnswer::Same,
                by_app: true,
                object: Some("node/1".parse().unwrap()),
                location: None,
                tags: Tags::from([("name".into(), format!("Shop {n}"))]),
                hours: None,
                kind: None,
                replaces: None,
            });
            ticket.facts = vec![
                fact("name", &format!("Shop {n}"), 0.2),
                fact("phone", "22 1", 0.8),
            ];
        }
        detail
    }

    #[test]
    fn a_photo_opens_over_the_list_and_a_fact_zooms_in() {
        let mut rt = runtime();
        let server = |detail| everything(vec![detail], vec![]);
        tell(&mut rt, server(detail("a", 4)));
        settle(&mut rt);
        assert_eq!(rt.state.number_in(Tab::Inbox), 0, "all are being read");
        tell(&mut rt, server(read(detail("a", 4))));
        settle(&mut rt);
        reach(&mut rt, "ticket-t2");
        let page = Page::Photo {
            walk_id: "a".into(),
            ticket_id: "t2".into(),
        };
        assert_eq!(*rt.state.pages.top(), page);
        let height = |rt: &Runtime<State>| rt.presented("viewer-photo").unwrap().0[3];
        let both = height(&rt);
        assert!(rt.find("done").is_some(), "there is nothing to decide");
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        assert!(
            height(&rt) > both * 1.5,
            "one fact is seen closer than both"
        );
        let (viewer, frame) = (
            rt.presented("viewer").unwrap().0,
            rt.presented("viewer-frame").unwrap().0,
        );
        assert!(frame[1] >= viewer[1] && frame[1] + frame[3] <= viewer[1] + viewer[3]);
        assert_eq!(rt.state.editing, ["name"]);
        tap(&mut rt, "cancel-edit");
        settle(&mut rt);
        assert_eq!((rt.state.look, height(&rt)), (Look::Step, both));
        assert!(rt.find("done").is_some());

        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Home);
    }

    #[test]
    fn a_failed_reading_can_be_tried_again() {
        let mut rt = runtime();
        let mut failed = detail("a", 1);
        failed.tickets[0].reading = ReadingState::Failed;
        failed.tickets[0].stuck = true;
        failed.tickets[0].problem = Some("The AI service did not answer.".into());
        tell(&mut rt, everything(vec![failed], vec![]));
        settle(&mut rt);
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tap(&mut rt, "retry");
        let sent: Vec<_> = rt.state.start.as_ref().unwrap().0.try_iter().collect();
        assert!(matches!(&sent[..], [.., Command::Read(id)] if id == "t0"));
        assert!(
            sent.iter()
                .any(|c| matches!(c, Command::Enlarge(sha256) if sha256 == "a0"))
        );
    }

    /// Such photos are from before the app refused them.
    #[test]
    fn a_photo_without_a_location_can_only_be_removed() {
        let mut rt = runtime();
        let mut walk = checkable();
        let ticket = &mut walk.tickets[0];
        (ticket.location, ticket.stuck) = (None, true);
        ticket.state = TicketState::Working;
        tell(&mut rt, server(walk));
        settle(&mut rt);
        reach(&mut rt, "ticket-t0");
        assert!(rt.find("retry").is_none());
        tap(&mut rt, "remove");
        assert_eq!(sent(&rt), [Act::Remove]);
    }

    /// Picks two photos without a location, and as many others as are `left`.
    fn pick_without_location(rt: &mut Runtime<State>, left: usize) {
        rt.update(|s, _| {
            s.picked.insert("new".into(), 2 + left);
        });
        for blank in [0, 1] {
            tell(rt, News::LeftOut(LeftOut { photos: 1, blank }));
        }
        let news = News::Everything {
            walks: vec![checkable()],
            local: (0..left).map(|n| local("new", n as u32)).collect(),
            added_to: Some("new".into()),
        };
        tell(rt, news);
        pass(rt, 1.0);
    }

    #[test]
    fn the_panel_says_which_photos_were_left_out_and_why() {
        let mut rt = open_checkable();
        pick_without_location(&mut rt, 2);
        let [_, top, _, height] = place_of(&rt, "panel");
        let line = place_of(&rt, "left-out");
        assert!(line[1] >= top && line[1] + line[3] <= top + height);
        assert_eq!(
            heard(&rt, "left-out").label(),
            Some("2 left out, without a location. Why?")
        );
        let open = |rt: &mut Runtime<State>| {
            tap(rt, "left-out");
            pass(rt, 1.0);
            let heard = rt.accessibility_json().to_string();
            assert!(heard.contains("2 photos have no location") && heard.contains("photo picker"));
        };
        // A tap beside it only closes it.
        open(&mut rt);
        rt.pointer_down(100.0, 100.0);
        rt.pointer_up(100.0, 100.0);
        pass(&mut rt, 1.0);
        assert!(rt.state.ask.is_none() && rt.find("left-out").is_some());
        open(&mut rt);
        tap(&mut rt, "confirm");
        pass(&mut rt, 1.0);
        assert!(rt.find("left-out").is_none() && rt.find("panel").is_some());
    }

    #[test]
    fn what_was_left_out_goes_away_with_the_panel() {
        let mut rt = open_checkable();
        pick_without_location(&mut rt, 0);
        // There is nothing to read, but the mapper has to hear why.
        assert!(rt.find("left-out").is_some() && rt.find("panel-bar").is_none());
        assert!(rt.find("add").is_none());
        // Its time does not run while it is being read, or behind a selection.
        tap(&mut rt, "left-out");
        pass(&mut rt, 12.0);
        rt.update(|s, tx| s.decline(tx));
        rt.update(|s, tx| s.hold_photo("t0", tx));
        pass(&mut rt, 12.0);
        rt.update(|s, _| s.selected.clear());
        pass(&mut rt, 1.0);
        assert!(rt.find("left-out").is_some());
        pass(&mut rt, 10.0);
        assert!(rt.find("panel").is_none() && rt.find("add").is_some());
        assert_eq!(rt.state.left_out, LeftOut::default());
    }

    /// Without a connection, they can wait for days.
    #[test]
    fn more_photos_can_be_added_while_others_wait() {
        let (mut rt, _) = open_with_new();
        assert!(rt.find("add").is_none() && rt.find("add-more").is_none());
        tell(&mut rt, News::Offline(Some("no route".into())));
        settle(&mut rt);
        let [left, top, width, height] = place_of(&rt, "panel");
        let more = place_of(&rt, "add-more");
        assert!(more[0] >= left && more[0] + more[2] <= left + width);
        assert!(more[1] >= top && more[1] + more[3] <= top + height);
        assert!(rt.find("add").is_none());
    }

    fn change(key: &str, value: &str, decision: Decision) -> Change {
        Change {
            key: key.into(),
            action: Action::Set,
            old: None,
            suggested: Some(value.into()),
            value: Some(value.into()),
            decision,
            source: "fact".into(),
            fact_id: Some(key.into()),
            optional: false,
            issues: vec![],
            old_hours: None,
            new_hours: None,
        }
    }

    /// A walk with another name and a new phone number, a place to choose, and a photo that is
    /// correct.
    fn checkable() -> WalkDetail {
        let mut detail = read(detail("a", 3));
        let name = Change {
            old: Some("Shop 0".into()),
            ..change("name", "Shop Zero", Decision::Pending)
        };
        let website = Change {
            action: Action::Remove,
            old: Some("https://old.pl".into()),
            suggested: None,
            value: None,
            source: "place_answer".into(),
            fact_id: None,
            ..change("website", "", Decision::Pending)
        };
        let tags = &mut detail.tickets[0].place.as_mut().unwrap().tags;
        tags.insert("website".into(), "https://old.pl".into());
        detail.tickets[0].changes =
            vec![name, change("phone", "+48 1", Decision::Pending), website];
        let place = |id: i64| Place {
            object: format!("node/{id}").parse().unwrap(),
            location: Location {
                lat: 1.0,
                lon: 2.0 + (id - 1) as f64 * 20.0 / 111_320.0,
            },
            tags: Tags::from([
                ("name".into(), format!("Place {id}")),
                ("shop".into(), "tea".into()),
            ]),
            distance_m: 5.0,
            chance: Some(0.4),
            same_hours: Some(id == 1),
            hours: None,
        };
        detail.tickets[1].state = TicketState::NeedsChoice;
        detail.tickets[1].place = None;
        detail.tickets[1].suggestion = Some(Suggestion {
            no_budget: false,
            answer: Some(PlaceAnswer::Same),
            kind: Some("shop=massage".into()),
            places: vec![place(1), place(2)],
        });
        detail
    }

    fn server(detail: WalkDetail) -> News {
        everything(vec![detail], vec![])
    }

    /// Does what the worker does with what is taken back, and returns how much that was.
    fn take_back(rt: &mut Runtime<State>) -> usize {
        let back = |command| match command {
            Command::TakeBack(done) => Some(done.id),
            _ => None,
        };
        let back: Vec<_> = commands(rt).into_iter().filter_map(back).collect();
        let n = back.len();
        for id in back {
            tell(rt, News::TakenBack(id));
        }
        n
    }

    /// What was sent to the worker since the last time.
    fn sent(rt: &Runtime<State>) -> Vec<Act> {
        let commands = rt.state.start.as_ref().unwrap().0.try_iter();
        let act = |command| match command {
            Command::Act(decided) | Command::Release(decided) => Some(decided.act),
            _ => None,
        };
        commands.filter_map(act).collect()
    }

    fn open_checkable() -> Runtime<State> {
        let mut rt = runtime();
        tell(&mut rt, server(checkable()));
        settle(&mut rt);
        rt
    }

    /// Scrolls until the element is on the screen, and taps it.
    fn reach(rt: &mut Runtime<State>, key: &str) {
        let key = key.to_owned();
        let target = key.clone();
        rt.update(move |_, tx| tx.scroll_into_view(target));
        settle(rt);
        tap(rt, &key);
        settle(rt);
    }

    #[test]
    fn photos_are_checked_one_by_one() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        let on = |rt: &Runtime<State>| match rt.state.pages.top() {
            Page::Photo { ticket_id, .. } => ticket_id.clone(),
            page => panic!("{page:?}"),
        };
        assert_eq!(on(&rt), "t1");
        tap(&mut rt, "photo-menu");
        settle(&mut rt);
        tap(&mut rt, "skip");
        assert_eq!(on(&rt), "t2");
        settle(&mut rt);
        assert_eq!(
            rt.state.pages.depth(),
            2,
            "the skipped photo is not behind this one"
        );

        tap(&mut rt, "done");
        settle(&mut rt);
        assert_eq!(on(&rt), "t0", "one that was passed over");

        // Every change has a button, and "Publish" waits for all of them in the same place.
        let button = rt.presented("locked").unwrap().0;
        let menu = rt.presented("photo-menu").unwrap().0;
        assert!(menu[0] > 300.0 && menu[1] < 100.0, "top right: {menu:?}");
        for step in ["name", "phone", "old-website"] {
            assert!(rt.find("done").is_none());
            tap(&mut rt, "locked");
            assert_eq!(on(&rt), "t0", "it only shows what is missing");
            let row = rt.presented("detail-website").unwrap().0;
            tap(&mut rt, &format!("tick-{step}"));
            // The second half of a double tap does not take it back.
            rt.frame(1.0 / 60.0);
            tap(&mut rt, &format!("tick-{step}"));
            settle(&mut rt);
            assert_eq!(rt.presented("detail-website").unwrap().0, row);
        }
        assert_eq!(rt.state.any_ticket("t0").unwrap().pending(), 0);
        assert_eq!(rt.presented("done").unwrap().0, button);
        tap(&mut rt, "done");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Home, "after the last one");
        let sent = sent(&rt);
        let keys: Vec<_> = sent
            .iter()
            .map(|act| match act {
                Act::Decide(decide) => decide.key.as_str(),
                Act::Done => "done",
                Act::Skip => "skip",
                _ => "?",
            })
            .collect();
        assert_eq!(keys, ["skip", "done", "name", "phone", "website", "done"]);
    }

    #[test]
    fn publishing_too_early_points_at_what_has_to_be_accepted() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        assert!(rt.find("toast").is_none() && rt.find("missing").is_none());
        // The lowest change is the only one left, and the list is at its start.
        for step in ["name", "phone"] {
            reach(&mut rt, &format!("tick-{step}"));
        }
        rt.update(|_, tx| tx.scroll_into_view("detail-name"));
        settle(&mut rt);
        tap(&mut rt, "locked");
        pass(&mut rt, 1.0);
        let [_, top, _, height] = rt.presented("missing").unwrap().0;
        assert_eq!(rt.presented("detail-website").unwrap().0[1], top);
        let toast = rt.presented("toast").unwrap().0;
        assert!(top + height <= toast[1], "the toast does not cover it");

        // It leaves by itself, and at once when the change is accepted.
        pass(&mut rt, TOLD);
        assert!(rt.state.missing().is_none() && rt.find("toast").is_none());
        tap(&mut rt, "locked");
        assert_eq!(rt.state.missing(), Some("old-website"));
        tap(&mut rt, "tick-old-website");
        assert!(rt.state.missing().is_none() && rt.find("done").is_some());

        // Another photo does not begin with it.
        tap(&mut rt, "tick-old-website");
        settle(&mut rt);
        tap(&mut rt, "tick-old-website");
        settle(&mut rt);
        tap(&mut rt, "locked");
        assert!(rt.state.missing().is_some());
        tap(&mut rt, "photo-back");
        pass(&mut rt, 1.0);
        assert!(rt.state.missing().is_some());
        tap(&mut rt, "ticket-t2");
        assert!(rt.state.missing().is_none());
    }

    #[test]
    fn an_answer_can_be_taken_back_and_changed() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        let step = |rt: &Runtime<State>| {
            let ticket = rt.state.any_ticket("t0").unwrap();
            rt.state.current_step(ticket).map(|step| step.id)
        };
        assert_eq!(step(&rt), None);
        for to in [Decision::Accepted, Decision::Pending] {
            tap(&mut rt, "tick-name");
            settle(&mut rt);
            assert_eq!(rt.state.any_ticket("t0").unwrap().changes[0].decision, to);
        }
        assert!(rt.find("locked").is_some());

        // The map's name is right after all, so its website is in no doubt.
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        assert_eq!(step(&rt).as_deref(), Some("name"));
        tap(&mut rt, "reject");
        settle(&mut rt);
        assert_eq!(step(&rt), None, "back to the list");
        assert!(rt.find("tick-name").is_none() && rt.find("tick-old-website").is_none());
        assert!(rt.find("detail-name").is_some() && rt.find("detail-website").is_some());
        tap(&mut rt, "detail-phone");
        settle(&mut rt);
        tap(&mut rt, "reject");
        settle(&mut rt);
        assert!(rt.find("done").is_some());
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        tap(&mut rt, "accept");
        settle(&mut rt);
        assert!(
            rt.find("tick-old-website").is_some() && rt.find("locked").is_some(),
            "now it is in doubt again"
        );
        let decided: Vec<_> = sent(&rt)
            .into_iter()
            .filter_map(|act| match act {
                Act::Decide(decide) => Some((decide.key, decide.decision)),
                _ => None,
            })
            .collect();
        use Decision::{Accepted, Pending, Rejected};
        let expected = [
            ("name", Accepted),
            ("name", Pending),
            ("name", Rejected),
            ("phone", Rejected),
            ("name", Accepted),
        ];
        assert_eq!(decided, expected.map(|(key, to)| (key.to_owned(), to)));
    }

    #[test]
    fn going_back_from_a_tag_leads_to_the_list() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        for way in ["gesture", "button"] {
            for (row, page) in [("detail-name", "reject"), ("place", "place-map")] {
                tap(&mut rt, row);
                settle(&mut rt);
                assert!(rt.find(page).is_some() && rt.find("place").is_none());
                if way == "gesture" {
                    assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
                } else {
                    tap(&mut rt, "step-back");
                }
                settle(&mut rt);
                assert_eq!(on(&rt), "t0", "{way}");
                assert!(rt.find("locked").is_some() && rt.find("place").is_some());
            }
        }
        assert!(sent(&rt).is_empty());
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Home);
    }

    #[test]
    fn the_map_behind_a_place_is_fetched_when_its_photo_opens() {
        let asked = |rt: &Runtime<State>| -> Vec<Vec<Piece>> {
            let tiles = |command| match command {
                Command::Tiles(tiles) => Some(tiles),
                _ => None,
            };
            commands(rt).into_iter().filter_map(tiles).collect()
        };
        let mut rt = open_checkable();
        rt.update(|s, _| {
            let ticket = s.any_ticket_mut("t0").unwrap();
            ticket.place.as_mut().unwrap().location = ticket.location;
        });
        assert!(asked(&rt).is_empty(), "not ahead");
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        let first = asked(&rt);
        assert_eq!(first.len(), 1, "once: {first:?}");
        assert!(!first[0].is_empty() && first[0].iter().all(|tile| tile.is_quiet));

        // Another map takes over, and what is still missing is asked for again after that.
        tap(&mut rt, "place");
        settle(&mut rt);
        let map = asked(&rt).concat();
        assert!(!map.is_empty() && map.iter().all(|tile| !tile.is_quiet));
        tap(&mut rt, "step-back");
        settle(&mut rt);
        assert_eq!(asked(&rt), first);

        // Nobody knows yet where a place is that was just chosen.
        let is_known = |rt: &Runtime<State>| {
            let ticket = rt.state.any_ticket("t0").unwrap();
            !rt.state.shown_card_tiles(ticket).is_empty()
        };
        let images = ImageCache::new(std::sync::Arc::new(|| {}));
        for tile in &first[0] {
            let image = images.rgba(1, 1, vec![255; 4]);
            rt.state.quiet_tiles.insert(tile.id, image);
        }
        assert!(rt.find("place-credit").is_none(), "nothing to credit yet");
        settle(&mut rt);
        assert!(is_known(&rt) && rt.find("place-credit").is_some());
        let other = AnswerPlace {
            expected_revision: 1,
            answer: PlaceAnswer::Same,
            object: "node/2".parse().ok(),
            location: None,
            replaces: None,
            kind: None,
        };
        rt.update(|s, tx| s.send_answer("t0", other, tx));
        assert!(rt.state.draft("t0").sent.is_some());
        assert!(!is_known(&rt));
    }

    #[test]
    fn nothing_open_is_ever_published() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        rt.update(|s, tx| s.publish("t0", tx));
        assert_eq!(state(&rt, "t0"), TicketState::NeedsReview);
        assert!(rt.state.ask.is_none() && rt.state.held.is_empty());
    }

    #[test]
    fn decisions_survive_an_older_answer_of_the_server() {
        let mut rt = open_checkable();
        rt.update(|s, _| s.decide("t0", &["phone".into()], Decision::Rejected, None));
        tell(&mut rt, server(checkable()));
        assert_eq!(rt.state.any_ticket("t0").unwrap().pending(), 2);
        // The server's answer to the decision itself is the truth.
        let mut saved = checkable().tickets.remove(0);
        saved.revision = 9;
        tell(&mut rt, News::Saved(Box::new(saved)));
        let ticket = rt.state.any_ticket("t0").unwrap();
        assert_eq!((ticket.revision, ticket.pending()), (9, 3));
        // And of one that was not possible, the real state comes with it.
        rt.update(|s, _| s.decide("t0", &["phone".into()], Decision::Rejected, None));
        let real = Box::new(checkable().tickets.remove(0));
        tell(&mut rt, News::NotSaved("t0".into(), Some(real)));
        assert_eq!(rt.state.any_ticket("t0").unwrap().pending(), 3);
    }

    #[test]
    fn a_value_can_be_written() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        tap(&mut rt, "edit");
        settle(&mut rt);
        assert_eq!(rt.state.edits[0].text, "Shop Zero");
        // Above the keyboard, both buttons are in one row.
        let high = place_of(&rt, "save-edit")[3];
        rt.set_keyboard_inset(300.0);
        settle(&mut rt);
        let (cancel, save) = (place_of(&rt, "cancel-edit"), place_of(&rt, "save-edit"));
        assert_eq!(
            (cancel[1], cancel[2], cancel[3]),
            (save[1], save[2], save[3])
        );
        assert_eq!(save[3], high);
        rt.set_keyboard_inset(0.0);
        settle(&mut rt);
        rt.update(|s, _| s.edits[0] = TextEdit::new(" Shop Nil "));
        tap(&mut rt, "save-edit");
        settle(&mut rt);
        let ticket = rt.state.any_ticket("t0").unwrap();
        assert_eq!(
            (
                ticket.changes[0].value.as_deref(),
                ticket.changes[0].decision
            ),
            (Some("Shop Nil"), Decision::Accepted)
        );
        assert!(rt.state.current_step(ticket).is_none(), "that is an answer");
        assert!(rt.state.editing.is_empty());

        // Taking it back does not forget what was written.
        tap(&mut rt, "tick-name");
        settle(&mut rt);
        let ticket = rt.state.any_ticket("t0").unwrap();
        assert_eq!(ticket.changes[0].value.as_deref(), Some("Shop Nil"));
        assert!(
            matches!(&sent(&rt)[..], [Act::Decide(a), Act::Decide(b)] if a.value == b.value
                && a.value.as_deref() == Some("Shop Nil") && b.decision == Decision::Pending)
        );

        // Writing what the map says already changes nothing.
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        tap(&mut rt, "edit");
        settle(&mut rt);
        rt.update(|s, _| s.edits[0] = TextEdit::new("Shop 0"));
        tap(&mut rt, "save-edit");
        settle(&mut rt);
        let ticket = rt.state.any_ticket("t0").unwrap();
        assert_eq!(ticket.changes[0].decision, Decision::Rejected);
        assert_eq!(ticket.changes[2].decision, Decision::Rejected);
        assert!(matches!(&sent(&rt)[..], [Act::Decide(_)]));
    }

    /// The server's answer to what was sent about `t1`.
    fn answer_with(rt: &mut Runtime<State>, change: impl FnOnce(&mut Ticket)) {
        let mut saved = checkable().tickets.remove(2);
        saved.id = "t1".into();
        change(&mut saved);
        tell(rt, News::Saved(Box::new(saved)));
        settle(rt);
    }

    #[test]
    fn tapping_a_place_only_previews_it_until_accepted() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        let accept = rt.find("accept").unwrap();
        let map = rt.presented("place-map").unwrap().0;
        let card = rt.presented("card-node/1").unwrap().0;
        let pin = rt.presented("dot-node/1").unwrap().0;
        assert!(
            card[1] >= map[1] && card[1] + card[3] <= pin[1],
            "{map:?} {card:?} {pin:?}"
        );
        let tools = rt.presented("new-pin").unwrap().0;
        assert!(pin[1] + pin[3] <= tools[1], "{pin:?} {tools:?}");
        assert!(tools[1] + tools[3] <= map[1] + map[3], "{map:?} {tools:?}");
        tap(&mut rt, "dot-node/2");
        settle(&mut rt);
        assert!(rt.find("card-node/2").is_some());
        assert!(sent(&rt).is_empty());
        assert_eq!(rt.find("accept"), Some(accept));
        tap(&mut rt, "accept");
        let first = sent(&rt);
        let [Act::Place(place)] = &first[..] else {
            panic!("{first:?}")
        };
        assert_eq!(
            (place.answer, place.object.unwrap().id, &place.kind),
            (PlaceAnswer::Same, 2, &None)
        );
        assert!(rt.find("saving").is_some() && rt.find("place-map").is_none());
        let suggestion = checkable().tickets[1].suggestion.clone();
        answer_with(&mut rt, |ticket| {
            ticket.place.as_mut().unwrap().object = "node/2".parse().ok();
            ticket.suggestion = suggestion;
        });
        assert!(rt.find("done").is_some());

        // The mapper can still change their mind, or stay with the answer.
        tap(&mut rt, "place");
        settle(&mut rt);
        assert!(rt.find("card-node/2").is_some());
        tap(&mut rt, "accept");
        settle(&mut rt);
        assert!(rt.find("done").is_some());
        assert!(sent(&rt).is_empty());
    }

    #[test]
    fn tapping_the_card_below_a_photo_opens_the_full_map() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        tap(&mut rt, "preview");
        settle(&mut rt);
        assert!(matches!(rt.state.pages.top(), Page::Map { .. }));
        // The same place is still chosen, now with everything about it.
        assert_eq!(rt.state.draft("t1").object, "node/1".parse().ok());
        assert!(rt.find("use-place").is_some() && rt.find("replace-place").is_some());
        assert!(sent(&rt).is_empty());
        tap(&mut rt, "map-back");
        settle(&mut rt);
        assert!(rt.find("preview").is_some() && rt.find("accept").is_some());
    }

    #[test]
    fn a_new_place_is_put_on_the_map() {
        let mut rt = open_checkable();
        rt.update(|s, _| {
            s.any_ticket_mut("t1")
                .unwrap()
                .suggestion
                .as_mut()
                .unwrap()
                .answer = None
        });
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        assert!(rt.find("pin").is_some());
        assert!(sent(&rt).is_empty(), "it needs a position first");
        let start = rt.state.map.centre;
        let (x, y) = rt.find("place-map").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_move(x + 50.0, y);
        rt.pointer_up(x + 50.0, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.map.centre.lon < start.lon);
        tap(&mut rt, "accept");
        settle(&mut rt);
        assert!(matches!(rt.state.pages.top(), Page::Photo { .. }));
        let first = sent(&rt);
        let [Act::Place(place)] = &first[..] else {
            panic!("{first:?}")
        };
        assert_eq!((place.answer, place.object), (PlaceAnswer::New, None));
        let location = place.location.unwrap();
        assert!(location.lon < start.lon);

        // Without a guess, the type is chosen from the list.
        answer_with(&mut rt, |ticket| {
            let place = ticket.place.as_mut().unwrap();
            (place.answer, place.object) = (PlaceAnswer::New, None);
            place.location = Some(location);
            place.tags.clear();
        });
        assert!(rt.find("locked").is_some());
        tap(&mut rt, "tick-type");
        settle(&mut rt);
        rt.update(|s, _| s.filter = TextEdit::new("bubble"));
        reach(&mut rt, "kind-amenity=cafe");
        let second = sent(&rt);
        let [Act::Place(place)] = &second[..] else {
            panic!("{second:?}")
        };
        assert_eq!(place.kind.as_deref(), Some("amenity=cafe"));
        assert_eq!(place.location, Some(location), "it stays where it was put");
    }

    #[test]
    fn one_map_is_for_old_and_new_places() {
        let mut rt = open_map();
        let is_placing = |rt: &Runtime<State>| {
            let found = ["pin", "put-here", "stop-placing"].map(|key| rt.find(key).is_some());
            assert!(found == [true; 3] || found == [false; 3], "{found:?}");
            found[0]
        };
        assert!(!is_placing(&rt));
        tap(&mut rt, "start-placing");
        settle(&mut rt);
        assert!(is_placing(&rt) && rt.find("start-placing").is_none());
        tap(&mut rt, "stop-placing");
        settle(&mut rt);
        assert!(!is_placing(&rt));

        // A tap puts the mark there, and a tap on a place chooses again.
        tap(&mut rt, "start-placing");
        settle(&mut rt);
        let start = rt.state.map.centre;
        rt.pointer_down(100.0, 600.0);
        rt.pointer_up(100.0, 600.0);
        settle(&mut rt);
        let moved = rt.state.map.centre;
        assert!(moved.lon < start.lon && moved.lat < start.lat && is_placing(&rt));
        tap(&mut rt, "dot-node/2");
        settle(&mut rt);
        assert!(!is_placing(&rt) && rt.find("card-node/2").is_some());
        assert!(
            rt.find("start-placing").is_none(),
            "the card has its own buttons"
        );
        assert!(sent(&rt).is_empty());
    }

    #[test]
    fn a_place_can_be_replaced() {
        let mut rt = open_map();
        tap(&mut rt, "dot-node/2");
        settle(&mut rt);
        let (card, pin) = (
            rt.presented("card-node/2").unwrap().0,
            rt.presented("dot-node/2").unwrap().0,
        );
        assert!(
            card[1] > 60.0 && card[1] + card[3] <= pin[1],
            "{card:?} {pin:?}"
        );
        tap(&mut rt, "replace-place");
        settle(&mut rt);
        assert!(matches!(rt.state.pages.top(), Page::Photo { .. }));
        let first = sent(&rt);
        let [Act::Place(place)] = &first[..] else {
            panic!("{first:?}")
        };
        let old = "node/2".parse().ok();
        assert_eq!((place.answer, place.object), (PlaceAnswer::New, None));
        assert_eq!((place.replaces, place.location), (old, None));

        // It can still be moved, and has a type of its own.
        let position = Location { lat: 1.0, lon: 2.1 };
        let replacing = |ticket: &mut Ticket| {
            let place = ticket.place.as_mut().unwrap();
            (place.answer, place.object) = (PlaceAnswer::New, None);
            place.location = Some(position);
            place.replaces = Some(Replaced {
                object: "node/2".parse().unwrap(),
                tags: std::mem::take(&mut place.tags),
            });
        };
        answer_with(&mut rt, replacing);
        assert!(rt.find("locked").is_some());
        tap(&mut rt, "tick-type");
        settle(&mut rt);
        rt.update(|s, _| s.filter = TextEdit::new("bubble"));
        reach(&mut rt, "kind-amenity=cafe");
        answer_with(&mut rt, replacing);
        reach(&mut rt, "place");
        assert_eq!(rt.state.map.centre, position);
        tap(&mut rt, "accept");
        settle(&mut rt);
        let later = sent(&rt);
        assert_eq!(later.len(), 2);
        for act in &later {
            assert!(
                matches!(act, Act::Place(place) if place.replaces == old),
                "{act:?}"
            );
        }

        // A building cannot be deleted because its shop has gone.
        let mut places = rt.state.near["t1"].clone();
        places[1].object = "way/2".parse().unwrap();
        tell(&mut rt, News::Places("t1".into(), around(places)));
        rt.update(|s, tx| {
            s.expand_map("t1", tx);
        });
        settle(&mut rt);
        rt.update(|s, _| s.mark_place("t1", "way/2".parse().ok()));
        rt.update(|s, _| s.stop_placing());
        settle(&mut rt);
        assert!(rt.find("use-place").is_some() && rt.find("replace-place").is_none());
    }

    /// Without any house.
    fn around(places: Vec<Place>) -> Places {
        Places {
            places,
            addresses: None,
        }
    }

    /// A square house around a spot, this many metres to each side.
    fn house(at: Location, metres: f64, address: Option<&str>) -> Building {
        let corner = |north: f64, east: f64| {
            spot(Location {
                lat: at.lat + north * metres / 111_320.0,
                lon: at.lon + east * metres / 111_320.0,
            })
        };
        Building {
            walls: vec![vec![
                corner(-1.0, -1.0),
                corner(1.0, -1.0),
                corner(1.0, 1.0),
                corner(-1.0, 1.0),
                corner(-1.0, -1.0),
            ]],
            address: address.map(str::to_owned),
        }
    }

    #[test]
    fn a_pin_says_which_address_it_gets() {
        let mut rt = open_map();
        let mut places = rt.state.near["t1"].clone();
        for place in &mut places {
            place.tags.retain(|key, _| !key.starts_with("addr:"));
        }
        let photo = places[0].location;
        tap(&mut rt, "start-placing");
        settle(&mut rt);
        assert!(rt.find("pin-address").is_none(), "nothing is known yet");
        let addresses = Addresses {
            around: photo,
            radius_m: 300.0,
            houses: Houses {
                buildings: vec![house(photo, 8.0, Some("Long Street 1"))],
                points: vec![],
            },
        };
        let known = Places {
            places: places.clone(),
            addresses: Some(addresses),
        };
        tell(&mut rt, News::Places("t1".into(), known));
        rt.update(|s, _| s.map.centre = photo);
        settle(&mut rt);
        let shown =
            |rt: &Runtime<State>, words: &str| rt.accessibility_json().to_string().contains(words);
        assert!(shown(&rt, "Long Street 1"));
        let (bubble, pin) = (ends(&rt, "pin-address"), ends(&rt, "pin"));
        assert!(bubble.1 < pin.0, "{bubble:?} {pin:?}");
        rt.update(|s, _| s.map = s.map.dragged(0.0, 200.0));
        settle(&mut rt);
        assert!(shown(&rt, "No address") && !shown(&rt, "Long Street 1"));
        assert_eq!(ends(&rt, "pin"), pin);
        // Too far away to know.
        rt.update(|s, _| s.map.centre.lat += 1.0);
        settle(&mut rt);
        assert!(rt.find("pin-address").is_none());

        // The first place is in the house, and the other one is not.
        rt.update(|s, _| s.stop_placing());
        for (place, words) in places
            .iter()
            .zip(["Long Street 1", "No address: outside a building"])
        {
            rt.update(|s, _| s.mark_place("t1", Some(place.object)));
            settle(&mut rt);
            assert!(shown(&rt, words), "{words}");
        }
        // Its own address counts more, and the middle of an area says nothing.
        let mut place = places[0].clone();
        place.tags.insert("addr:street".into(), "Own Street".into());
        let own = rt.state.address_of("t1", &place);
        assert_eq!(own, Some(PinAddress::One("Own Street".into())));
        let mut area = places[1].clone();
        area.object.kind = ObjectType::Way;
        assert_eq!(rt.state.address_of("t1", &area), None);
    }

    #[test]
    fn the_address_of_a_pin_fits_on_a_small_map() {
        for scale in [1.0, 2.0] {
            let mut rt = small_phone(scale);
            rt.update(|s, tx| {
                s.back(tx);
            });
            settle(&mut rt);
            reach(&mut rt, "ticket-t1");
            let places = rt.state.map_places("t1").to_vec();
            let addresses = Addresses {
                around: places[0].location,
                radius_m: 300.0,
                houses: Houses::default(),
            };
            let known = Places {
                places: places.clone(),
                addresses: Some(addresses),
            };
            tell(&mut rt, News::Places("t1".into(), known));
            let map = ends(&rt, "place-map");
            rt.update(|s, tx| {
                s.start_placing("t1", tx);
                s.map.centre = places[0].location;
            });
            settle(&mut rt);
            let (bubble, pin) = (ends(&rt, "pin-address"), ends(&rt, "pin"));
            assert!(map.0 <= bubble.0, "{bubble:?} in {map:?} at {scale}");
            // The tip of the pin stays visible.
            assert!(bubble.1 < pin.1 - 8.0, "{bubble:?} {pin:?} at {scale}");
            assert_eq!(ends(&rt, "place-map"), map);
        }
    }

    /// The map with two places: one at the photo, and one 20 metres east of it.
    fn open_map() -> Runtime<State> {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        let mut places = checkable().tickets[1].suggestion.clone().unwrap().places;
        for (n, place) in places.iter_mut().enumerate() {
            place.location = Location {
                lat: 1.0,
                lon: 2.0 + n as f64 * 20.0 / 111_320.0,
            };
        }
        tell(&mut rt, News::Places("t1".into(), around(places)));
        tap(&mut rt, "new-pin");
        settle(&mut rt);
        tap(&mut rt, "cancel-pin");
        settle(&mut rt);
        reach(&mut rt, "on-map");
        assert!(matches!(rt.state.pages.top(), Page::Map { .. }));
        rt
    }

    #[test]
    fn the_map_says_who_made_it() {
        const COPYRIGHT: &str = "openstreetmap.org/copyright";
        let mut rt = open_map();
        // Nothing covers it, not even the card of a place.
        tap(&mut rt, "dot-node/1");
        settle(&mut rt);
        tap(&mut rt, "map-authors");
        let asked = format!("{:?}", rt.take_url_requests());
        assert!(asked.contains(COPYRIGHT), "{asked}");
        assert!(rt.find("card-node/1").is_some(), "it was no tap on the map");

        let mut rt = runtime();
        tap(&mut rt, "settings");
        settle(&mut rt);
        reach(&mut rt, "map-licence");
        let asked = format!("{:?}", rt.take_url_requests());
        assert!(asked.contains(COPYRIGHT), "{asked}");
        rt.update(|_, tx| tx.scroll_to_y("settings-content", 1.0e6));
        settle(&mut rt);
        let words = rt.presented("about-the-map").unwrap().0;
        assert!(words[1] + words[3] < 844.0 - 24.0, "{words:?}");
    }

    #[test]
    fn the_map_shows_messages() {
        let mut rt = open_map();
        tell(&mut rt, News::Notice("No browser could be opened".into()));
        tell(&mut rt, News::Offline(Some("no route".into())));
        settle(&mut rt);
        let [_, back, _, height] = place_of(&rt, "map-back");
        assert!(place_of(&rt, "map-notice")[1] >= back + height);
        // The card of a place has room below them.
        tap(&mut rt, "dot-node/1");
        settle(&mut rt);
        let [_, last, _, height] = place_of(&rt, "map-offline");
        assert!(place_of(&rt, "card-node/1")[1] >= last + height);
        tap(&mut rt, "map-notice");
        settle(&mut rt);
        assert!(rt.find("map-notice").is_none() && rt.find("card-node/1").is_some());
    }

    #[test]
    fn a_place_is_chosen_on_the_map() {
        let mut rt = open_map();
        assert!(rt.state.map.zoom > 18.0, "close enough to tell doors apart");
        let size = rt.state.map_size;
        assert_eq!(size, (390.0, 844.0), "it fills the screen");
        assert!(rt.find("use-place").is_none(), "nothing is marked");

        tap(&mut rt, "dot-node/1");
        settle(&mut rt);
        assert!(rt.find("card-node/1").is_some());
        assert!(sent(&rt).is_empty(), "looking is not an answer");
        let pin = rt.presented("dot-node/1").unwrap().0;
        let card = rt.presented("card-node/1").unwrap().0;
        assert!(
            card[1] > 60.0 && card[1] + card[3] <= pin[1],
            "{card:?} above {pin:?}"
        );
        assert!(card[0] >= 0.0 && card[0] + card[2] <= size.0);

        // Another pin takes over, and the map closes it.
        tap(&mut rt, "dot-node/2");
        settle(&mut rt);
        assert!(rt.find("card-node/1").is_none() && rt.find("card-node/2").is_some());
        rt.pointer_down(20.0, 800.0);
        rt.pointer_up(20.0, 800.0);
        settle(&mut rt);
        assert!(rt.find("card-node/2").is_none());

        tap(&mut rt, "dot-node/2");
        settle(&mut rt);
        tap(&mut rt, "use-place");
        settle(&mut rt);
        assert!(matches!(rt.state.pages.top(), Page::Photo { .. }));
        let sent = sent(&rt);
        assert!(matches!(&sent[..], [Act::Place(place)] if place.object.unwrap().id == 2));
    }

    #[test]
    fn two_fingers_zoom_the_map() {
        let mut rt = open_map();
        let start = rt.state.map;
        let frame = |rt: &mut Runtime<State>| rt.frame(1.0 / 60.0);
        rt.touch(1, TouchPhase::Started, 150.0, 400.0, 1.00);
        frame(&mut rt);
        rt.touch(2, TouchPhase::Started, 250.0, 400.0, 1.02);
        frame(&mut rt);
        for step in 1..=20 {
            let far = step as f32 * 5.0;
            let time = 1.02 + f64::from(step) * 0.01;
            rt.touch(1, TouchPhase::Moved, 150.0 - far, 400.0, time);
            rt.touch(2, TouchPhase::Moved, 250.0 + far, 400.0, time);
            frame(&mut rt);
        }
        let closer = rt.state.map;
        assert!(
            closer.zoom > start.zoom + 0.7,
            "{} from {}",
            closer.zoom,
            start.zoom
        );
        // What was between the fingers is still there.
        let middle = |view: View| view.dragged(195.0 - 200.0, 422.0 - 400.0).centre;
        let (x, y) = closer.position(rt.state.map_size, middle(start));
        assert!(
            (x - 200.0).abs() < 8.0 && (y - 400.0).abs() < 8.0,
            "{x} {y}"
        );

        // One finger leaves before the other, and does not take the map with it.
        rt.touch(2, TouchPhase::Ended, 350.0, 400.0, 1.3);
        frame(&mut rt);
        rt.touch(1, TouchPhase::Moved, 90.0, 300.0, 1.32);
        frame(&mut rt);
        rt.touch(1, TouchPhase::Ended, 90.0, 300.0, 1.34);
        settle(&mut rt);
        let (x, y) = rt.state.map.position(rt.state.map_size, closer.centre);
        assert!(
            (x - 195.0).abs() < 1.0 && (y - 422.0).abs() < 1.0,
            "{x} {y}"
        );
        assert!(rt.state.draft("t1").object.is_none());
    }

    /// Two fingers on the photo move apart, until it is about twice as large.
    fn pinch_the_photo(rt: &mut Runtime<State>) {
        let (x, y) = rt.find("viewer").unwrap();
        let start = rt.presented("viewer-photo").unwrap().0;
        rt.touch(1, TouchPhase::Started, x - 40.0, y, 1.00);
        rt.frame(1.0 / 60.0);
        rt.touch(2, TouchPhase::Started, x + 40.0, y, 1.02);
        rt.frame(1.0 / 60.0);
        for step in 1..=20 {
            let far = 40.0 + step as f32 * 3.0;
            let time = 1.02 + f64::from(step) * 0.01;
            rt.touch(1, TouchPhase::Moved, x - far, y, time);
            rt.touch(2, TouchPhase::Moved, x + far, y, time);
            rt.frame(1.0 / 60.0);
        }
        let now = rt.presented("viewer-photo").unwrap().0;
        assert!(now[3] > start[3] * 1.5, "it follows at once: {now:?}");
        rt.touch(2, TouchPhase::Ended, x + 100.0, y, 1.3);
        rt.touch(1, TouchPhase::Ended, x - 100.0, y, 1.3);
        settle(rt);
        let after = rt.presented("viewer-photo").unwrap().0;
        assert!((after[3] - now[3]).abs() < 1.0, "and stays there");
    }

    #[test]
    fn fingers_move_the_photo_until_a_tap_or_another_step() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        let photo = |rt: &Runtime<State>| rt.presented("viewer-photo").unwrap().0;
        let step = photo(&rt);

        // Without fingers, everything is as ever.
        tap(&mut rt, "viewer");
        settle(&mut rt);
        assert_eq!(rt.state.look, Look::Whole);
        let whole = photo(&rt);
        tap(&mut rt, "viewer");
        settle(&mut rt);
        assert_eq!(photo(&rt), step);

        // From the whole photo, and back to the step.
        tap(&mut rt, "viewer");
        settle(&mut rt);
        pinch_the_photo(&mut rt);
        let by_hand = photo(&rt);
        assert!(by_hand[3] > whole[3] * 1.5);
        tap(&mut rt, "viewer");
        settle(&mut rt);
        assert_eq!((rt.state.look, photo(&rt)), (Look::Step, step));

        // One finger moves it, and is not a tap.
        tap(&mut rt, "viewer");
        settle(&mut rt);
        pinch_the_photo(&mut rt);
        let before = photo(&rt);
        let (x, y) = rt.find("viewer").unwrap();
        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        for by in 1..=10 {
            rt.pointer_move(x, y + by as f32 * 3.0);
            rt.frame(1.0 / 60.0);
        }
        let dragged = photo(&rt);
        assert!(dragged[1] > before[1] + 10.0, "{before:?} {dragged:?}");
        rt.pointer_up(x, y + 30.0);
        settle(&mut rt);
        assert!(rt.state.by_hand.is_some());

        // Writing keeps the view, and another step does not.
        let by_hand = rt.state.by_hand;
        let ticket = rt.state.any_ticket("t0").unwrap().clone();
        let now = rt.state.current_step(&ticket).unwrap();
        rt.update(move |s, tx| s.start_editing(&now, tx));
        settle(&mut rt);
        assert_eq!(rt.state.by_hand, by_hand);
        rt.update(|s, tx| s.go_on(tx));
        settle(&mut rt);
        assert_eq!(rt.state.by_hand, None);
    }

    #[test]
    fn a_photo_fills_the_screen_and_the_page_below_stays_as_it_was() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        // From the whole photo, or it is close already.
        tap(&mut rt, "viewer");
        settle(&mut rt);
        pinch_the_photo(&mut rt);
        let photo = |rt: &Runtime<State>, key: &str| rt.presented(key).unwrap().0;
        let before = (rt.state.by_hand, photo(&rt, "viewer-photo"));
        let (x, y) = rt.find("full-photo").unwrap();
        // Twice, which must not open it twice.
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
        }
        settle(&mut rt);
        assert!(matches!(rt.state.pages.top(), Page::Picture { sha256 } if sha256 == "a0"));
        assert_eq!(rt.state.pages.entries().len(), 3);

        // All of it, until fingers move it.
        let whole = photo(&rt, "picture-photo");
        assert!(whole[0] >= 0.0 && whole[0] + whole[2] <= 390.5, "{whole:?}");
        assert!((whole[2] - 390.0).abs() < 1.0 || (whole[3] - 844.0).abs() < 1.0);
        rt.touch(1, TouchPhase::Started, 150.0, 400.0, 1.00);
        rt.frame(1.0 / 60.0);
        rt.touch(2, TouchPhase::Started, 240.0, 400.0, 1.02);
        rt.frame(1.0 / 60.0);
        for step in 1..=20 {
            let (by, time) = (step as f32 * 4.0, 1.02 + f64::from(step) * 0.01);
            rt.touch(1, TouchPhase::Moved, 150.0 - by, 400.0, time);
            rt.touch(2, TouchPhase::Moved, 240.0 + by, 400.0, time);
            rt.frame(1.0 / 60.0);
        }
        rt.touch(2, TouchPhase::Ended, 320.0, 400.0, 1.3);
        rt.touch(1, TouchPhase::Ended, 70.0, 400.0, 1.3);
        settle(&mut rt);
        assert!(photo(&rt, "picture-photo")[2] > whole[2] * 1.5);
        tap(&mut rt, "picture");
        settle(&mut rt);
        assert_eq!(photo(&rt, "picture-photo"), whole);

        // News does not disturb the page below.
        tell(&mut rt, server(checkable()));
        settle(&mut rt);
        tap(&mut rt, "picture-back");
        settle(&mut rt);
        assert_eq!((rt.state.by_hand, photo(&rt, "viewer-photo")), before);
        assert!(rt.find("step-back").is_some(), "still in the same step");
    }

    #[test]
    fn the_way_back_from_the_whole_photo_is_below_the_clock() {
        let mut rt = small_phone(1.0);
        tap(&mut rt, "full-photo");
        settle(&mut rt);
        rt.update(|s, _| s.notice = Some("It did not work.".into()));
        settle(&mut rt);
        assert_eq!(ends(&rt, "picture").0, 32.0);
        let back = ends(&rt, "picture-back");
        assert_eq!(back.0, 32.0 + 6.0);
        assert!(ends(&rt, "picture-notice").0 >= back.1, "below the button");
    }

    #[test]
    fn writing_goes_on_after_a_look_at_the_whole_photo() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        let ticket = rt.state.any_ticket("t0").unwrap().clone();
        let step = rt.state.current_step(&ticket).unwrap();
        rt.update(move |s, tx| s.start_editing(&step, tx));
        settle(&mut rt);
        assert!(rt.state.is_writing());
        rt.update(|s, _| s.edits[0].text = "Half a na".into());
        tap(&mut rt, "full-photo");
        settle(&mut rt);
        assert!(!rt.state.is_writing(), "the keyboard is gone");
        tap(&mut rt, "picture-back");
        settle(&mut rt);
        assert_eq!(rt.state.edits[0].text, "Half a na");
        assert!(rt.find("edit-0").is_some());
    }

    #[test]
    fn a_double_tap_comes_closer() {
        let mut rt = open_map();
        let start = rt.state.map;
        for _ in 0..2 {
            rt.pointer_down(60.0, 700.0);
            rt.pointer_up(60.0, 700.0);
            rt.frame(1.0 / 60.0);
        }
        settle(&mut rt);
        let closer = rt.state.map;
        assert!(closer.zoom > start.zoom + 0.5, "{}", closer.zoom);
        assert!(closer.centre.lat < start.centre.lat, "towards the finger");
        // Once is not enough.
        rt.pointer_down(300.0, 700.0);
        rt.pointer_up(300.0, 700.0);
        settle(&mut rt);
        assert_eq!(rt.state.map, closer);
    }

    #[test]
    fn a_thrown_map_glides_on() {
        let mut rt = open_map();
        let start = rt.state.map.centre;
        rt.pointer_down(200.0, 500.0);
        for step in 1..=6 {
            rt.pointer_move(200.0, 500.0 - step as f32 * 15.0);
            rt.frame(1.0 / 60.0);
        }
        let held = rt.state.map.centre;
        rt.pointer_up(200.0, 410.0);
        settle(&mut rt);
        let end = rt.state.map.centre;
        assert!(held.lat < start.lat && end.lat < held.lat);
    }

    /// What a phone says that has these photos.
    fn here<'a>(photos: impl IntoIterator<Item = &'a str>) -> Here {
        let sharp: HashSet<_> = photos.into_iter().map(str::to_owned).collect();
        Here {
            any: sharp.clone(),
            sharp,
        }
    }

    /// As after updating a second phone: photos that were added on another one, the first of them not read yet.
    fn open_elsewhere() -> Runtime<State> {
        let mut rt = runtime();
        let mut walk = checkable();
        walk.tickets[0].state = TicketState::Working;
        walk.tickets[0].reading = ReadingState::Waiting;
        walk.tickets[0].facts.clear();
        walk.tickets[0].photos[0].read_by = None;
        tell(&mut rt, server(walk));
        tell(&mut rt, News::Here(Here::default()));
        settle(&mut rt);
        rt
    }

    #[test]
    fn a_photo_that_only_another_phone_can_read_says_so_and_can_be_removed() {
        let mut rt = open_elsewhere();
        // This phone has nothing to do, so nothing is on its way.
        assert!(rt.find("panel").is_none());
        let heard = rt.accessibility_json().to_string();
        assert!(heard.contains("not on this phone") && heard.contains("without its picture"));
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        let heard = rt.accessibility_json().to_string();
        assert!(
            heard.contains("The photo itself is not on this phone") && !heard.contains("Reading")
        );
        assert!(rt.find("no-picture").is_some() && rt.find("viewer").is_none());
        tap(&mut rt, "remove");
        settle(&mut rt);
        assert!(sent(&rt).is_empty());
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert_eq!(sent(&rt), [Act::Remove]);
    }

    #[test]
    fn a_photo_that_is_added_here_too_can_be_read_here() {
        let mut rt = open_elsewhere();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tell(&mut rt, News::Here(here(["a0"])));
        settle(&mut rt);
        assert!(rt.find("viewer").is_some() && rt.find("remove").is_none());
        let commands = rt.state.start.as_ref().unwrap().0.try_iter();
        let shows =
            |command: &Command| matches!(command, Command::Enlarge(sha256) if sha256 == "a0");
        assert!(commands.last().is_some_and(|command| shows(&command)));
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert!(rt.find("panel").is_some());
    }

    #[test]
    fn a_place_can_be_checked_and_published_without_its_picture() {
        let mut rt = open_elsewhere();
        tap(&mut rt, "ticket-t2");
        settle(&mut rt);
        assert!(rt.find("no-picture").is_some() && rt.find("full-photo").is_none());
        tap(&mut rt, "done");
        settle(&mut rt);
        assert_ne!(on(&rt), "t2");
        // An old photo of which only the small copy is left, which no connection can change.
        let small = Here {
            any: HashSet::from(["a1".to_owned()]),
            ..Here::default()
        };
        tell(&mut rt, News::Here(small));
        while on(&rt) != "t1" {
            rt.update(|s, tx| s.next_photo(tx));
            settle(&mut rt);
        }
        assert!(rt.find("viewer").is_some() && rt.find("small-copy").is_some());
    }

    #[test]
    fn a_photo_that_could_not_be_read_is_removed_without_a_question() {
        let mut rt = runtime();
        let mut walk = checkable();
        walk.tickets[0].stuck = true;
        tell(&mut rt, server(walk));
        settle(&mut rt);
        reach(&mut rt, "ticket-t0");
        rt.update(|s, tx| s.remove("t0", tx));
        assert_eq!((&rt.state.ask, sent(&rt)), (&None, vec![Act::Remove]));
    }

    #[test]
    fn a_photo_can_be_removed_from_its_menu() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tap(&mut rt, "photo-menu");
        settle(&mut rt);
        assert!(rt.find("skip").is_some());
        let top = |key| place_of(&rt, key)[1];
        assert!(top("remove") > top("skip"), "what harms comes last");
        // A tap elsewhere and the way back only close the menu.
        tap(&mut rt, "menu-away");
        settle(&mut rt);
        assert!(rt.find("remove").is_none());
        tap(&mut rt, "photo-menu");
        settle(&mut rt);
        assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
        settle(&mut rt);
        assert!(rt.find("remove").is_none());
        assert!(matches!(rt.state.pages.top(), Page::Photo { ticket_id, .. } if ticket_id == "t0"));

        // It asks, and "no" leaves everything as it was.
        let ask = |rt: &mut Runtime<State>| {
            tap(rt, "photo-menu");
            settle(rt);
            tap(rt, "remove");
            settle(rt);
            assert!(rt.find("ask").is_some() && rt.find("remove").is_none());
        };
        ask(&mut rt);
        tap(&mut rt, "cancel");
        settle(&mut rt);
        assert!(rt.find("ask").is_none() && rt.state.ticket("a", "t0").is_some());
        assert_eq!(sent(&rt), []);

        // The question goes away with what it was about.
        ask(&mut rt);
        let mut gone = checkable();
        gone.tickets[0].state = TicketState::Ready;
        tell(&mut rt, server(gone));
        assert_eq!(rt.state.ask, None);
        tell(&mut rt, server(checkable()));
        settle(&mut rt);

        ask(&mut rt);
        tap(&mut rt, "confirm");
        assert!(rt.state.ticket("a", "t0").is_none());
        assert!(rt.state.leaving("t0").is_some(), "its page slides away");
        settle(&mut rt);
        assert!(matches!(rt.state.pages.top(), Page::Photo { ticket_id, .. } if ticket_id == "t1"));
        assert_eq!(sent(&rt), [Act::Remove]);
        assert!(rt.state.leaving.is_empty());
        // An older answer does not bring it back, but a refusal does.
        tell(&mut rt, server(checkable()));
        assert_eq!(rt.state.tickets("a").len(), 2);
        tell(&mut rt, News::NotSaved("t0".into(), None));
        tell(&mut rt, server(checkable()));
        assert_eq!(rt.state.tickets("a").len(), 3);
    }

    /// Taps next to what is open, and swipes to go back, which Android first tells as a touch.
    #[test]
    fn only_what_is_open_can_be_reached_and_closed() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        let page = rt.state.pages.top().clone();
        let mut time = 1.0;
        for (key, name) in [("menu", "More"), ("ask", "Remove this photo?")] {
            for goes_back in [false, true] {
                tap(&mut rt, "photo-menu");
                settle(&mut rt);
                if key == "ask" {
                    tap(&mut rt, "remove");
                    settle(&mut rt);
                }
                let heard = rt.accessibility_json().to_string();
                assert!(heard.contains(name) && heard.contains("modal"), "{heard}");
                for behind in ["photo-back", "photo-menu", "accept", "-away"] {
                    assert!(!heard.contains(behind), "{behind} is behind {key}");
                }

                time += 2.0;
                rt.touch(1, TouchPhase::Started, 4.0, 300.0, time);
                pass(&mut rt, 0.1);
                assert!(
                    rt.find(key).is_some(),
                    "it is not known yet what this will be"
                );
                if goes_back {
                    rt.touch(1, TouchPhase::Cancelled, 4.0, 300.0, time + 0.1);
                    assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
                } else {
                    rt.touch(1, TouchPhase::Ended, 4.0, 300.0, time + 0.1);
                }
                pass(&mut rt, 0.5);
                assert!(rt.find(key).is_none());
                assert_eq!(rt.state.pages.top(), &page);
                let heard = rt.accessibility_json().to_string();
                assert!(heard.contains("photo-back"));
            }
        }
    }

    #[test]
    fn chatgpt_gets_the_photo_and_what_is_being_written() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        tap(&mut rt, "edit");
        settle(&mut rt);
        rt.state.edits[0] = TextEdit::new("Shop Null");
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("large.jpg");
        std::fs::write(&file, "a photo").unwrap();
        let ticket = rt.state.ticket("a", "t0").unwrap().clone();
        let sha256 = ticket.photos[0].sha256.clone();
        tell(&mut rt, News::Large(sha256, file.clone(), Vec::new()));
        let share = rt.state.question(&ticket);
        assert_eq!(share.files, [file]);

        tap(&mut rt, "photo-menu");
        settle(&mut rt);
        tap(&mut rt, "ask-chatgpt");
        assert_eq!(rt.state.menu, None);
        assert_eq!(rt.state.notice, None);
        let copied = rt.take_copy_request().unwrap();
        assert_eq!(copied.content().text(), share.text.unwrap());
        assert!(
            copied
                .content()
                .text()
                .contains("I'm writing: name=Shop Null")
        );
        assert!(!rt.state.editing.is_empty(), "nothing is lost");

        // Android has deleted the file.
        drop(folder);
        assert!(rt.state.question(&ticket).files.is_empty());
    }

    #[test]
    fn what_came_back_says_why() {
        let mut rt = runtime();
        let mut walk = checkable();
        walk.tickets[0].problem = Some("The map changed.".into());
        tell(&mut rt, server(walk));
        settle(&mut rt);
        reach(&mut rt, "ticket-t0");
        assert!(rt.find("problem").is_some() && rt.find("place").is_some());
        tap(&mut rt, "detail-name");
        settle(&mut rt);
        assert!(rt.find("problem").is_some());
    }

    #[test]
    fn what_is_done_shows_whether_it_was_sent() {
        let mut rt = runtime();
        let mut walk = checkable();
        walk.tickets[1].place = walk.tickets[0].place.clone();
        for ticket in &mut walk.tickets {
            ticket.state = TicketState::Ready;
        }
        walk.tickets[0].problem = Some("No account.".into());
        walk.tickets[2].state = TicketState::Sent;
        walk.tickets[2].map_url = Some("https://example.org/changeset/1".into());
        tell(&mut rt, server(walk));
        settle(&mut rt);
        assert!(rt.find("nothing").is_some(), "there is nothing to do");
        let title = heard(&rt, "lists");
        let words = "Inbox, 0, not all sent. Show another list";
        assert_eq!(title.label(), Some(words), "nobody misses it");
        switch(&mut rt, 1);

        reach(&mut rt, "ticket-t2");
        assert!(rt.find("open-map").is_some());
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert_eq!(
            rt.state.tab,
            Tab::Done,
            "the way back leads to the same list"
        );
        reach(&mut rt, "ticket-t1");
        assert!(rt.find("reopen").is_none(), "it is on its way");
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        reach(&mut rt, "ticket-t0");
        for key in ["reopen", "photo-menu", "open-map"] {
            assert!(rt.find(key).is_none(), "it waits, and nobody can change it");
        }
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        let mut later = checkable();
        for ticket in &mut later.tickets {
            ticket.state = TicketState::Sent;
        }
        tell(&mut rt, server(later));
        settle(&mut rt);
        assert!(rt.find("ticket-t1").is_some());
        assert_eq!(
            heard(&rt, "lists").label(),
            Some("Done, 3. Show another list")
        );
    }

    #[test]
    fn a_photo_that_is_on_the_map_can_be_removed() {
        let mut rt = runtime();
        let mut walk = checkable();
        walk.tickets[2].state = TicketState::Sent;
        walk.tickets[2].map_url = Some("https://example.org/node/1".into());
        tell(&mut rt, server(walk.clone()));
        settle(&mut rt);
        switch(&mut rt, 1);
        reach(&mut rt, "ticket-t2");
        tap(&mut rt, "photo-menu");
        settle(&mut rt);
        for key in ["skip", "ask-chatgpt"] {
            assert!(rt.find(key).is_none(), "there is nothing left to decide");
        }
        tap(&mut rt, "remove");
        settle(&mut rt);
        let heard = rt.accessibility_json().to_string();
        assert!(heard.contains("stays on OpenStreetMap"));
        assert_eq!(sent(&rt), []);
        tap(&mut rt, "confirm");
        settle(&mut rt);
        assert_eq!(sent(&rt), [Act::Remove]);
        assert_eq!(
            (rt.state.pages.top(), rt.state.tab),
            (&Page::Home, Tab::Done)
        );
        tell(&mut rt, server(walk));
        settle(&mut rt);
        assert!(rt.state.ticket("a", "t2").is_none() && rt.find("ticket-t2").is_none());
    }

    /// The last photo of the walk, with all of it recorded.
    fn open_last(rt: &mut Runtime<State>) {
        reach(rt, "ticket-t2");
        assert!(rt.find("done").is_some());
    }

    fn state(rt: &Runtime<State>, id: &str) -> TicketState {
        rt.state.any_ticket(id).unwrap().state
    }

    #[test]
    fn the_server_hears_of_done_after_five_seconds() {
        let mut rt = open_checkable();
        open_last(&mut rt);
        tap(&mut rt, "done");
        pass(&mut rt, 0.1);
        assert!(
            !matches!(rt.state.pages.top(), Page::Photo { ticket_id, .. } if ticket_id == "t2")
        );
        assert!(rt.find("photo-undo-t2").is_some());
        assert_eq!(rt.state.held[0].left, 5);
        pass(&mut rt, 2.0);
        assert_eq!(rt.state.held[0].left, 3);
        // Undo takes the count's place in the header, clear of the photo.
        assert!(rt.find("photo-remaining").is_none());
        let [left, top, w, h] = rt.presented("photo-undo-t2").unwrap().0;
        assert!(top + h <= rt.presented("viewer").unwrap().0[1]);
        // An older answer of the server does not take it back.
        tell(&mut rt, server(checkable()));
        assert_eq!(state(&rt, "t2"), TicketState::Ready);
        pass(&mut rt, 2.7);
        assert_eq!((rt.state.held[0].left, sent(&rt)), (1, vec![]));
        pass(&mut rt, 0.4);
        assert_eq!(sent(&rt), [Act::Done]);
        // A tap that comes a little late does nothing, and hits nothing else.
        let page = rt.state.pages.top().clone();
        tap(&mut rt, "photo-undo-t2");
        assert_eq!((rt.state.pages.top(), sent(&rt)), (&page, vec![]));
        assert_eq!(state(&rt, "t2"), TicketState::Ready);
        pass(&mut rt, 1.0);
        assert!(rt.state.held.is_empty());
        settle(&mut rt);
        assert!(rt.find("photo-undo-t2").is_none());
        let [x, _, width, _] = rt.presented("photo-remaining").unwrap().0;
        assert!((x + width - left - w).abs() < 1.0);
    }

    #[test]
    fn only_what_was_sent_is_said_to_be_on_the_map() {
        let says = |rt: &Runtime<State>, words: &str| {
            let nodes = rt.accessibility_tree().nodes;
            let mut said = nodes
                .iter()
                .flat_map(|(_, node)| [node.label(), node.value()]);
            assert!(said.any(|said| said == Some(words)), "{words}");
        };
        let news = |last: TicketState, problem: Option<&str>| {
            let mut walk = checkable();
            for ticket in &mut walk.tickets[..2] {
                ticket.state = TicketState::Sent;
            }
            walk.tickets[2].state = last;
            walk.tickets[2].problem = problem.map(str::to_owned);
            server(walk)
        };
        let mut rt = runtime();
        tell(&mut rt, news(TicketState::NeedsReview, None));
        settle(&mut rt);
        open_last(&mut rt);
        let waits = "2 places are on the map, 1 not sent yet.";

        tap(&mut rt, "done");
        pass(&mut rt, 1.0);
        assert!(rt.find("home-undo-t2").is_some());
        says(&rt, waits);
        let top = rt.presented("nothing").unwrap().0[1];

        tap(&mut rt, "home-undo-t2");
        assert_eq!(take_back(&mut rt), 1);
        pass(&mut rt, 1.0);
        assert!(rt.find("done").is_some(), "it is to do again");

        tap(&mut rt, "done");
        pass(&mut rt, 7.0);
        assert!(rt.state.held.is_empty());
        says(&rt, waits);
        tell(&mut rt, News::Offline(Some("No connection.".into())));
        settle(&mut rt);
        says(&rt, waits);
        tell(&mut rt, News::Offline(None));

        // The server has it, and then OpenStreetMap does not answer at first.
        rt.update(|s, _| s.unsent.clear());
        for problem in [None, Some("No answer.")] {
            tell(&mut rt, news(TicketState::Ready, problem));
            settle(&mut rt);
            says(&rt, waits);
        }
        tell(&mut rt, news(TicketState::Sent, None));
        settle(&mut rt);
        says(&rt, "3 places are on the map.");
        assert_eq!(rt.presented("nothing").unwrap().0[1], top, "nothing jumps");
    }

    #[test]
    fn publishing_is_explained_until_it_is_confirmed_once() {
        let mut rt = open_checkable();
        rt.state.knows_publishing = false;
        open_last(&mut rt);
        let page = rt.state.pages.top().clone();
        let is_known = |command: &Command| matches!(command, Command::KnowsPublishing);
        commands(&rt);

        // Every way to say no leaves everything as it was, and the next tap asks again.
        for way in ["cancel", "beside", "back"] {
            tap(&mut rt, "done");
            pass(&mut rt, 0.05);
            assert!(rt.find("ask").is_some(), "{way}");
            // The second half of a double tap is no answer.
            for answer in ["cancel", "confirm"] {
                tap(&mut rt, answer);
            }
            assert!(rt.state.ask.is_some() && rt.state.held.is_empty(), "{way}");
            pass(&mut rt, 0.5);
            match way {
                "cancel" => tap(&mut rt, "cancel"),
                "beside" => rt.update(|s, tx| s.decline(tx)),
                _ => {
                    assert!(rt.back_gesture(rune::BackGestureEvent::Committed));
                }
            }
            pass(&mut rt, 0.5);
            assert!(rt.find("ask").is_none(), "{way}");
            assert_eq!(rt.state.pages.top(), &page);
            assert!(
                rt.state.held.is_empty() && commands(&rt).is_empty(),
                "{way}"
            );
        }

        // It goes away with what it was about.
        tap(&mut rt, "done");
        pass(&mut rt, 0.5);
        let mut gone = checkable();
        gone.tickets[2].state = TicketState::Sent;
        tell(&mut rt, server(gone));
        assert_eq!(rt.state.ask, None);
        tell(&mut rt, server(checkable()));
        pass(&mut rt, 0.5);
        assert!(rt.find("ask").is_none());

        tap(&mut rt, "done");
        pass(&mut rt, 0.5);
        tap(&mut rt, "confirm");
        pass(&mut rt, 0.5);
        assert!(rt.find("ask").is_none() && *rt.state.pages.top() != page);
        assert_eq!(state(&rt, "t2"), TicketState::Ready);
        let all = commands(&rt);
        assert_eq!(all.iter().filter(|command| is_known(command)).count(), 1);
        assert!(
            all.iter()
                .any(|command| matches!(command, Command::Hold(_)))
        );

        // Never again on this phone, whoever is signed in.
        tell(&mut rt, guest());
        tell(&mut rt, signed("tom"));
        assert!(rt.state.knows_publishing);
    }

    /// The example, ready to be published, as the worker would show it.
    fn example(state: TicketState) -> WalkDetail {
        let mut detail = checkable();
        detail.walk.id = EXAMPLE.into();
        detail.tickets.drain(..2);
        let ticket = &mut detail.tickets[0];
        ticket.is_example = true;
        ticket.state = state;
        detail
    }

    #[test]
    fn the_example_is_added_once_and_says_that_it_is_one() {
        let mut rt = runtime();
        tell(&mut rt, guest());
        (rt.state.may_offer, rt.state.can_ask) = (true, true);
        tell(&mut rt, everything(vec![], vec![]));
        settle(&mut rt);
        commands(&rt);
        tap(&mut rt, "example");
        rt.update(|s, _| s.add_example());
        let adds = |command: &&Command| matches!(command, Command::AddExample);
        assert_eq!(commands(&rt).iter().filter(adds).count(), 1);
        tell(&mut rt, News::Offline(Some("no connection".into())));

        let photo = LocalPhoto {
            walk_id: EXAMPLE.into(),
            ..local("a", 2)
        };
        let added = News::Everything {
            walks: vec![],
            local: vec![photo],
            added_to: Some(EXAMPLE.into()),
        };
        tell(&mut rt, added);
        settle(&mut rt);
        assert!(rt.find("welcome").is_none() && rt.find("offer").is_none());
        let said = rt.accessibility_json().to_string();
        assert!(said.contains("Example photo, in line"), "{said}");
        assert!(!said.contains("No connection, 1"), "it needs none: {said}");

        let mut reading = example(TicketState::Working);
        reading.tickets[0].reading = ReadingState::Waiting;
        reading.tickets[0].turn = Turn::InLine;
        tell(&mut rt, server(reading));
        let sign = |rt: &Runtime<State>| rt.state.sign(rt.state.any_ticket("t2").unwrap());
        assert_eq!(sign(&rt), Some(Sign::InLine));
        tell(&mut rt, server(example(TicketState::NeedsReview)));
        settle(&mut rt);
        assert_eq!(sign(&rt), Some(Sign::Example));
        assert!(offers_ended(&rt) == 0 && rt.state.may_offer);
    }

    #[test]
    fn publishing_the_example_explains_it_and_leads_back_to_the_steps() {
        for is_signed_in in [false, true] {
            let mut rt = runtime();
            if !is_signed_in {
                tell(&mut rt, guest());
            }
            tell(&mut rt, server(example(TicketState::NeedsReview)));
            settle(&mut rt);
            open_last(&mut rt);
            tap(&mut rt, "photo-menu");
            settle(&mut rt);
            assert!(rt.find("ask-chatgpt").is_none() && rt.find("skip").is_some());
            rt.state.menu = None;
            settle(&mut rt);
            commands(&rt);

            tap(&mut rt, "done");
            settle(&mut rt);
            assert_eq!(rt.state.ask, Some(Ask::Example("t2".into())));
            let said = rt.accessibility_json().to_string();
            assert_eq!(said.contains("sign in with OpenStreetMap"), !is_signed_in);
            tap(&mut rt, "cancel");
            settle(&mut rt);
            assert!(rt.find("done").is_some() && sent(&rt).is_empty());
            tap(&mut rt, "done");
            settle(&mut rt);
            tap(&mut rt, "confirm");
            settle(&mut rt);
            // There is nothing to take back.
            assert!(rt.state.held.is_empty());
            assert_eq!(sent(&rt), [Act::Done]);
            assert_eq!(*rt.state.pages.top(), Page::Home);
            assert_eq!(state(&rt, "t2"), TicketState::Sent);
            assert!(rt.find("welcome").is_some() && rt.find("example").is_none());

            switch(&mut rt, 1);
            reach(&mut rt, "ticket-t2");
            let said = rt.accessibility_json().to_string();
            assert!(said.contains("Example, not published"), "{said}");
            tap(&mut rt, "photo-menu");
            settle(&mut rt);
            tap(&mut rt, "remove");
            settle(&mut rt);
            let said = rt.accessibility_json().to_string();
            assert!(!said.contains("stays on OpenStreetMap"), "{said}");
            tap(&mut rt, "confirm");
            settle(&mut rt);
            switch(&mut rt, 0);
            assert!(rt.find("example").is_some(), "it can be tried again");
        }
    }

    #[test]
    fn the_example_does_not_count_as_a_place_on_the_map() {
        let mut rt = runtime();
        let mut own = detail("b", 1);
        own.tickets[0].state = TicketState::Sent;
        let walks = vec![example(TicketState::Sent), own];
        tell(&mut rt, everything(walks, vec![]));
        settle(&mut rt);
        let said = rt.accessibility_json().to_string();
        assert!(said.contains("1 place is on the map."), "{said}");
        rt.state.selected = ["t2".to_owned()].into();
        assert!(!rt.state.is_selection_on_map());
        rt.state.selected = ["t0".to_owned(), "t2".to_owned()].into();
        assert!(rt.state.is_selection_on_map());
    }

    /// The smallest phone there is, with the largest text, on the first photo.
    fn small_phone(text_scale: f32) -> Runtime<State> {
        let mut rt = runtime_of((360.0, 640.0));
        rt.set_safe_area([32.0, 0.0, 20.0, 0.0]);
        rt.set_system_text_scale(text_scale);
        tell(&mut rt, server(checkable()));
        settle(&mut rt);
        reach(&mut rt, "ticket-t0");
        rt
    }

    /// Top and bottom.
    fn ends(rt: &Runtime<State>, key: &str) -> (f32, f32) {
        let [_, y, _, height] = rt.presented(key).unwrap_or_else(|| panic!("no {key}")).0;
        (y, y + height)
    }

    #[test]
    fn the_main_button_stays_in_place_at_every_text_size() {
        for scale in [0.85, 1.0, 1.3, 2.0] {
            let mut rt = small_phone(scale);
            let ticket = rt.state.any_ticket("t0").unwrap().clone();
            let steps = crate::review::steps(&ticket, &rt.state.draft("t0"));
            assert!(steps.len() > 3);
            let mut places = Vec::new();
            for step in steps {
                rt.update(|s, tx| s.open_step(&step.id, tx));
                settle(&mut rt);
                // Changing the place opens the map, whose button is the same one.
                places.push(ends(&rt, "last-row"));
                let shown = ["card", "place-map"].into_iter();
                let mut shown = shown.filter(|key| rt.presented(key).is_some());
                let (top, bottom) = ends(&rt, shown.next().unwrap());
                assert!(bottom - top > 60.0, "{} at {scale}", step.id);
            }
            assert!(
                places.iter().all(|place| *place == places[0]),
                "{places:?} at {scale}"
            );
            assert!(places[0].1 <= 640.0 - 20.0, "{places:?} at {scale}");
        }
    }

    #[test]
    fn what_is_being_written_stays_visible_with_large_text() {
        let mut rt = small_phone(2.0);
        rt.update(|s, tx| {
            let ticket = s.any_ticket("t0").unwrap().clone();
            s.open_step("name", tx);
            let step = s.current_step(&ticket).unwrap();
            s.start_editing(&step, tx);
        });
        settle(&mut rt);
        rt.set_keyboard_inset(300.0);
        settle(&mut rt);
        let (field, card, save) = (
            ends(&rt, "edit-0"),
            ends(&rt, "card"),
            ends(&rt, "save-edit"),
        );
        assert!(
            card.0 <= field.0 && field.1 <= card.1,
            "{field:?} in {card:?}"
        );
        assert!(save.1 <= 640.0 - 300.0, "{save:?}");
    }

    #[test]
    fn a_new_text_size_counts_at_once() {
        let mut rt = small_phone(1.0);
        let height = |rt: &Runtime<State>| {
            let (top, bottom) = ends(rt, "last-row");
            bottom - top
        };
        let before = height(&rt);
        rt.set_system_text_scale(2.0);
        settle(&mut rt);
        assert!(height(&rt) > before + 10.0);
        rt.set_system_text_scale(1.0);
        settle(&mut rt);
        assert_eq!(height(&rt), before);
    }

    #[test]
    fn choosing_a_place_moves_nothing_and_its_card_fits() {
        for scale in [1.0, 2.0] {
            let mut rt = small_phone(scale);
            rt.update(|s, tx| {
                s.back(tx);
            });
            settle(&mut rt);
            reach(&mut rt, "ticket-t1");
            let map = ends(&rt, "place-map");
            let places = rt.state.map_places("t1").to_vec();
            for chosen in [None, Some(places[0].object)] {
                rt.update(|s, _| s.mark_place("t1", chosen));
                settle(&mut rt);
                assert_eq!(ends(&rt, "place-map"), map, "{chosen:?} at {scale}");
            }
            rt.update(|s, tx| {
                s.expand_map("t1", tx);
            });
            settle(&mut rt);
            rt.update(|s, _| s.mark_place("t1", Some(places[0].object)));
            settle(&mut rt);
            let card = ends(&rt, &format!("card-{}", places[0].object));
            assert!(card.0 >= 32.0 && card.1 <= 620.0, "{card:?} at {scale}");
            let button = ends(&rt, "use-place");
            assert!(card.0 < button.0 && button.1 < card.1);
        }
    }

    #[test]
    fn a_question_reaches_the_edge_of_the_screen_behind_androids_buttons() {
        let mut rt = open_checkable();
        rt.set_safe_area([24.0, 0.0, 48.0, 0.0]);
        rt.state.knows_publishing = false;
        open_last(&mut rt);
        tap(&mut rt, "done");
        pass(&mut rt, 1.0);
        let ends = |key: &str| {
            let [_, y, _, height] = rt.presented(key).unwrap().0;
            y + height
        };
        assert!((ends("ask") - 844.0).abs() < 0.5);
        assert!((ends("ask-away") - 844.0).abs() < 0.5);
        // Its own buttons stay above them.
        assert!(ends("cancel") <= 844.0 - 48.0);
    }

    #[test]
    fn only_a_tap_beside_a_drawer_closes_it() {
        let mut rt = open_checkable();
        rt.state.knows_publishing = false;
        open_last(&mut rt);
        tap(&mut rt, "done");
        pass(&mut rt, 1.0);
        let [x, y, ..] = rt.presented("ask").unwrap().0;
        let mut touch = |y: f32, time: f64| {
            rt.touch(1, TouchPhase::Started, x + 100.0, y, time);
            rt.frame(1.0 / 60.0);
            rt.touch(1, TouchPhase::Ended, x + 100.0, y, time + 0.05);
            pass(&mut rt, 0.5);
            rt.find("ask").is_some()
        };
        // Between its edge and its words.
        assert!(touch(y + 8.0, 1.0));
        assert!(!touch(y - 20.0, 3.0));
    }

    #[test]
    fn done_can_be_taken_back_in_time() {
        let mut rt = open_checkable();
        open_last(&mut rt);
        let on = |rt: &Runtime<State>, id: &str| matches!(rt.state.pages.top(), Page::Photo { ticket_id, .. } if ticket_id == id);
        // Right away, while the page still slides, and later.
        for wait in [0.3, 2.0] {
            tap(&mut rt, "done");
            pass(&mut rt, 0.05);
            rt.update(|s, tx| s.undo(tx));
            assert!(!on(&rt, "t2"), "the second half of a double tap");
            pass(&mut rt, wait);
            tap(&mut rt, "photo-undo-t2");
            pass(&mut rt, 0.1);
            tell(&mut rt, server(checkable()));
            assert!(!on(&rt, "t2"), "it is not certain yet");
            assert_eq!(state(&rt, "t2"), TicketState::Ready);
            assert_eq!(take_back(&mut rt), 1);
            pass(&mut rt, 1.0);
            assert!(on(&rt, "t2") && rt.find("done").is_some());
            assert_eq!(state(&rt, "t2"), TicketState::NeedsReview);
            assert_eq!(rt.state.pages.depth(), 2);
        }
        pass(&mut rt, 6.0);
        assert_eq!(sent(&rt), []);

        // Of several, the last one comes back first.
        tap(&mut rt, "done");
        pass(&mut rt, 0.5);
        rt.update(|s, tx| {
            for keys in ["name", "phone", "website"] {
                s.decide("t0", &[keys.into()], Decision::Rejected, None);
            }
            let walk_id = "a".into();
            s.show_photo(walk_id, "t0".into(), tx);
        });
        pass(&mut rt, 1.0);
        tap(&mut rt, "done");
        pass(&mut rt, 0.5);
        tap(&mut rt, "photo-undo-t0");
        assert_eq!(take_back(&mut rt), 1);
        pass(&mut rt, 0.5);
        assert!(on(&rt, "t0") && rt.find("photo-undo-t2").is_some());
        let done = |rt: &Runtime<State>| sent(rt).iter().filter(|act| **act == Act::Done).count();
        assert_eq!(done(&rt), 0);
        // Leaving the app sends the rest.
        rt.update(|s, _| s.release());
        assert_eq!(done(&rt), 1);
        assert_eq!(state(&rt, "t0"), TicketState::NeedsReview);
    }

    /// What the app does with a decision, in the order of the commands.
    fn steps_of(rt: &Runtime<State>) -> Vec<(&'static str, Decided)> {
        let step = |command| match command {
            Command::Act(decided) => Some(("act", decided)),
            Command::Hold(decided) => Some(("hold", decided)),
            Command::Release(decided) => Some(("release", decided)),
            Command::TakeBack(decided) => Some(("take back", decided)),
            _ => None,
        };
        commands(rt).into_iter().filter_map(step).collect()
    }

    #[test]
    fn done_is_saved_at_once_and_builds_on_what_was_decided() {
        let mut rt = open_checkable();
        rt.state.osm_id = 7;
        for key in ["name", "phone", "website"] {
            rt.update(|s, _| s.decide("t0", &[key.into()], Decision::Accepted, None));
        }
        reach(&mut rt, "ticket-t0");
        tap(&mut rt, "done");
        let steps = steps_of(&rt);
        let names: Vec<_> = steps.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["act", "act", "act", "hold"]);
        for pair in steps.windows(2) {
            let ((_, first), (_, second)) = (&pair[0], &pair[1]);
            assert!(first.order < second.order && first.id != second.id);
            assert_eq!(second.after.as_ref(), Some(&first.id));
        }
        let done = steps[3].1.clone();
        let whose = (done.osm_id, done.walk_id.as_str(), done.ticket_id.as_str());
        assert_eq!((whose, &done.act), ((7, "a", "t0"), &Act::Done));

        // One of them is refused, so "Publish" would send something else.
        tell(&mut rt, News::NotSaved("t0".into(), None));
        assert_eq!(steps_of(&rt), [("take back", done)]);
        assert!(rt.state.held.is_empty());
        for _ in 0..2 {
            tell(&mut rt, News::NotSaved("t0".into(), None));
        }
        tell(&mut rt, server(checkable()));
        assert_eq!(rt.state.any_ticket("t0").unwrap().pending(), 3);
        pass(&mut rt, 6.0);
        assert_eq!(steps_of(&rt), []);
    }

    fn unsent(order: u64, ticket_id: &str, act: Act) -> Decided {
        Decided {
            id: format!("id-{order}"),
            osm_id: 4,
            order,
            walk_id: "a".into(),
            ticket_id: ticket_id.into(),
            revision: 1,
            after: None,
            act,
        }
    }

    #[test]
    fn what_was_decided_before_a_restart_is_not_asked_again() {
        let decide = |key: &str| {
            Act::Decide(Decide {
                expected_revision: 0,
                key: key.into(),
                decision: Decision::Accepted,
                value: (key == "phone").then(|| "+48 2".into()),
            })
        };
        let place = AnswerPlace {
            expected_revision: 0,
            answer: PlaceAnswer::Same,
            object: "node/2".parse().ok(),
            replaces: None,
            location: None,
            kind: None,
        };
        let waiting = vec![
            unsent(3, "t0", decide("name")),
            unsent(4, "t0", decide("phone")),
            unsent(5, "t1", Act::Place(place)),
            unsent(6, "t2", Act::Done),
            unsent(8, "t3", Act::Remove),
            unsent(9, "t4", Act::Skip),
        ];
        let mut walk = checkable();
        walk.walk.photo_count = 5;
        for id in ["t3", "t4"] {
            let mut ticket = walk.tickets[0].clone();
            ticket.id = id.into();
            walk.tickets.push(ticket);
        }
        let mut rt = runtime();
        tell(&mut rt, signed("anna"));
        tell(&mut rt, News::Unsent(waiting));
        // It is not carried out yet.
        for _ in 0..2 {
            tell(&mut rt, server(walk.clone()));
            let ticket = rt.state.any_ticket("t0").unwrap();
            assert_eq!(ticket.pending(), 1);
            assert_eq!(ticket.changes[1].value.as_deref(), Some("+48 2"));
            assert_eq!(state(&rt, "t2"), TicketState::Ready);
            assert!(rt.state.any_ticket("t3").is_none());
            assert_eq!(state(&rt, "t4"), TicketState::Skipped);
        }
        settle(&mut rt);
        settle(&mut rt);
        reach(&mut rt, "ticket-t1");
        assert!(rt.find("saving").is_some() && rt.find("place-map").is_none());
        let sent_place = rt.state.draft("t1").sent;
        assert_eq!(
            sent_place,
            Some(SentPlace::Place("Place 2".into(), "chosen"))
        );

        // New decisions come after the old ones.
        commands(&rt);
        rt.update(|s, _| s.decide("t0", &["website".into()], Decision::Accepted, None));
        let new = steps_of(&rt).remove(0).1;
        assert_eq!((new.order, new.after.as_deref()), (10, Some("id-4")));

        // The server's answers replace what the phone assumed.
        let mut done = walk.tickets[2].clone();
        done.state = TicketState::Sent;
        tell(&mut rt, News::Saved(Box::new(done)));
        assert_eq!(state(&rt, "t2"), TicketState::Sent);
        tell(&mut rt, News::NotSaved("t3".into(), None));
        tell(&mut rt, server(walk));
        assert!(rt.state.any_ticket("t3").is_some());
    }

    #[test]
    fn a_ticket_that_is_further_already_stays_as_it_is() {
        let mut rt = runtime();
        tell(&mut rt, signed("anna"));
        tell(&mut rt, News::Unsent(vec![unsent(1, "t2", Act::Done)]));
        let mut walk = checkable();
        walk.tickets[2].state = TicketState::Sent;
        tell(&mut rt, server(walk));
        assert_eq!(state(&rt, "t2"), TicketState::Sent);
    }

    fn on(rt: &Runtime<State>) -> &str {
        match rt.state.pages.top() {
            Page::Photo { ticket_id, .. } => ticket_id,
            _ => "",
        }
    }

    /// On the photo whose place is to be chosen. The phone has large copies of these photos, and small ones of
    /// all.
    fn open_offline(photos: &[&str]) -> Runtime<State> {
        let mut rt = open_checkable();
        let mut there = here(photos.iter().copied());
        there.any.extend(["a0", "a1", "a2"].map(str::to_owned));
        tell(&mut rt, News::Here(there));
        tell(&mut rt, News::Offline(Some("no route".into())));
        reach(&mut rt, "ticket-t1");
        rt
    }

    #[test]
    fn checking_goes_on_without_a_connection() {
        let mut rt = open_offline(&["a0", "a1", "a2"]);
        tap(&mut rt, "accept");
        settle(&mut rt);
        let mut chosen = checkable().tickets.remove(1);
        chosen.state = TicketState::NeedsReview;
        chosen.place = checkable().tickets[2].place.clone();
        tell(&mut rt, News::Saved(Box::new(chosen)));
        settle(&mut rt);
        assert_eq!(on(&rt), "t1");
        tap(&mut rt, "done");
        settle(&mut rt);
        assert_eq!(on(&rt), "t2", "the next one is the next in the list");
    }

    #[test]
    fn a_small_copy_says_so() {
        let mut rt = open_offline(&["a0"]);
        assert!(rt.find("small-copy").is_some());
        tell(&mut rt, News::Offline(None));
        settle(&mut rt);
        assert!(
            rt.find("small-copy").is_some(),
            "no connection brings the large one"
        );
        let rt = open_offline(&["a1"]);
        assert!(rt.find("small-copy").is_none());
    }

    #[test]
    fn a_small_copy_is_explained_where_nothing_covers_it() {
        for scale in [0.85, 1.0, 1.15, 1.3, 2.0] {
            let mut rt = small_phone(scale);
            let small = Here {
                any: HashSet::from(["a0".to_owned()]),
                ..Here::default()
            };
            tell(&mut rt, News::Here(small));
            tell(&mut rt, News::Offline(Some("no route".into())));
            settle(&mut rt);
            let (_, message) = ends(&rt, "photo-offline");
            if scale > 1.0 {
                assert!(rt.find("small-copy").is_none(), "there is no room for both");
                tell(&mut rt, News::Offline(None));
                settle(&mut rt);
            } else {
                assert!(message < ends(&rt, "small-copy").0, "{scale}");
            }
            let button = rt.presented("full-photo").unwrap().0;
            let hint = rt.presented("small-copy").unwrap().0;
            assert!(button[0] + button[2] <= hint[0], "{button:?} {hint:?}");
            tell(&mut rt, News::Here(here(["a0"])));
            settle(&mut rt);
            assert!(rt.find("small-copy").is_none());
        }
    }

    #[test]
    fn what_can_be_tapped_is_read_aloud_with_all_its_words() {
        let is_read = |rt: &Runtime<State>, words: &str| {
            // Only this has the names that come from what is inside.
            let heard = rt.accessibility_json().to_string();
            assert!(heard.contains(&format!("\"name\":\"{words}\"")), "{words}");
        };
        let mut walk = checkable();
        let ticket = &mut walk.tickets[0];
        ticket.state = TicketState::Working;
        ticket.facts[1].certain = false;
        ticket.facts.push(Fact {
            id: "hours".into(),
            kind: "hours".into(),
            text: None,
            hours: Some(vec![HoursRule {
                days: vec![Day::Mo, Day::Tu, Day::We],
                closed: false,
                intervals: vec![Interval {
                    open: "09:00".into(),
                    close: "18:00".into(),
                }],
            }]),
            certain: true,
            ..ticket.facts[1].clone()
        });
        let mut rt = runtime();
        tell(&mut rt, server(walk));
        rt.update(|s, tx| s.show_photo("a".into(), "t0".into(), tx));
        settle(&mut rt);
        // The number is the one on the photo.
        for words in [
            "1 name Shop 0",
            "2 opening_hours Mon–Wed 9:00–18:00",
            "3 phone not sure 22 1",
        ] {
            is_read(&rt, words);
        }

        let mut walk = checkable();
        let place = walk.tickets[0].place.as_mut().unwrap();
        (place.answer, place.object) = (PlaceAnswer::New, None);
        place.location = Some(Location { lat: 1.0, lon: 2.0 });
        place.tags.clear();
        tell(&mut rt, server(walk));
        rt.update(|s, tx| s.open_step("type", tx));
        settle(&mut rt);
        is_read(&rt, "shop=alcohol alcohol to take away");
        is_read(&rt, "shop=bakery");
    }

    #[test]
    fn every_photo_is_in_one_of_three_lists() {
        let mut rt = open_checkable();
        let shown = |rt: &Runtime<State>| {
            ["ticket-t0", "ticket-t1", "ticket-t2"].map(|key| rt.find(key).is_some())
        };
        assert_eq!(shown(&rt), [true; 3]);
        switch(&mut rt, 2);
        assert_eq!(shown(&rt), [false; 3]);

        // A skipped photo changes its list, and comes back when it is checked after all.
        switch(&mut rt, 0);
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        tap(&mut rt, "photo-menu");
        settle(&mut rt);
        tap(&mut rt, "skip");
        settle(&mut rt);
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert_eq!(shown(&rt), [true, false, true]);
        switch(&mut rt, 2);
        assert_eq!(shown(&rt), [false, true, false]);
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        tap(&mut rt, "reopen");
        settle(&mut rt);
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert_eq!(rt.state.tab, Tab::Inbox);
    }

    fn wishes(rt: &Runtime<State>) -> Vec<Vec<Wish>> {
        let wishes = commands(rt)
            .into_iter()
            .filter_map(|command| match command {
                Command::Edits(wishes) => Some(wishes),
                _ => None,
            });
        wishes.collect()
    }

    fn open_edits(rt: &mut Runtime<State>) {
        for key in ["settings", "open-edits"] {
            tap(rt, key);
            settle(rt);
        }
    }

    #[test]
    fn older_edits_come_while_scrolling() {
        let mut rt = runtime();
        open_edits(&mut rt);
        assert!(rt.find("edits-loading").is_some() && rt.find("no-edits").is_none());
        assert_eq!(wishes(&rt), [[Wish::Newest]]);
        let page = |ids, next| Answer::Edits(Ok(edits_page(ids, next)));
        let news = News::Edits(Wish::Newest, page((51..=100).rev(), Some("a")));
        tell(&mut rt, news);
        settle(&mut rt);
        assert!(rt.find("edit-100").is_some());
        assert!(rt.find("edit-51").is_none(), "far below the screen");
        assert!(wishes(&rt).is_empty(), "nobody is near the end");

        rt.update(|_, tx| tx.scroll_to_y("edits-list", 1.0e6));
        settle(&mut rt);
        let older = Wish::Before("a".into());
        assert_eq!(wishes(&rt), [[older.clone()]], "asked once");
        // The list ends here, after only a few more.
        tell(&mut rt, News::Edits(older, page((48..=51).rev(), None)));
        settle(&mut rt);
        assert!(rt.find("edit-48").is_some() && rt.find("more-edits").is_none());
        assert!(wishes(&rt).is_empty());
    }

    #[test]
    fn a_short_page_of_edits_is_not_the_end() {
        let mut rt = runtime();
        open_edits(&mut rt);
        wishes(&rt);
        for (wish, id, next) in [(Wish::Newest, 9, "a"), (Wish::Before("a".into()), 8, "b")] {
            let answer = Answer::Edits(Ok(edits_page([id], Some(next))));
            tell(&mut rt, News::Edits(wish, answer));
            settle(&mut rt);
            assert_eq!(wishes(&rt), [[Wish::Before(next.into())]]);
        }
        // After some trouble, the mapper decides when to go on.
        let trouble = Answer::Edits(Err("no answer".into()));
        tell(&mut rt, News::Edits(Wish::Before("b".into()), trouble));
        settle(&mut rt);
        assert!(wishes(&rt).is_empty());
        tap(&mut rt, "retry-edits");
        assert_eq!(wishes(&rt), [[Wish::Before("b".into())]]);
    }

    #[test]
    fn an_edit_opens_at_once_and_its_details_follow() {
        let mut rt = runtime();
        open_edits(&mut rt);
        let page = Answer::Edits(Ok(edits_page([9], None)));
        tell(&mut rt, News::Edits(Wish::Newest, page));
        settle(&mut rt);
        wishes(&rt);
        tap(&mut rt, "edit-9");
        settle(&mut rt);
        assert!(rt.find("edit-map").is_some() && rt.find("edit-loading").is_some());
        let asked = commands(&rt);
        let detail = Wish::Detail(9);
        let is_detail = |c: &Command| matches!(c, Command::Edits(all) if *all == [detail.clone()]);
        assert!(asked.iter().any(is_detail));
        assert!(
            asked
                .iter()
                .any(|c| matches!(c, Command::Tiles(tiles) if !tiles.is_empty()))
        );

        let trouble = Answer::Detail(Err("no answer".into()));
        tell(&mut rt, News::Edits(detail.clone(), trouble));
        settle(&mut rt);
        tap(&mut rt, "retry-edit");
        assert_eq!(wishes(&rt), [[detail.clone()]]);
        let header = rt.presented("made-with").unwrap().0;
        let known = Answer::Detail(Ok(Box::new(edit_detail(9))));
        tell(&mut rt, News::Edits(detail, known));
        settle(&mut rt);
        assert!(rt.find("object-node/1").is_some() && rt.find("edit-loading").is_none());
        let nodes = rt.accessibility_tree().nodes;
        assert!(
            nodes
                .iter()
                .any(|(_, node)| node.label() == Some("name, Changed: Tea, Tea & Co"))
        );
        assert!(rt.find("only-changed").is_none());
        assert_eq!(
            rt.presented("made-with").unwrap().0,
            header,
            "nothing jumps"
        );

        // The second time, nothing is asked.
        tap(&mut rt, "edit-back");
        settle(&mut rt);
        wishes(&rt);
        tap(&mut rt, "edit-9");
        settle(&mut rt);
        assert_eq!(wishes(&rt), [Vec::new()]);
        assert!(rt.find("object-node/1").is_some());
        tap(&mut rt, "edit-menu");
        settle(&mut rt);
        assert!(rt.find("open-source").is_none(), "it has no photo here");
        tap(&mut rt, "open-edit");
        settle(&mut rt);
        assert!(rt.find("menu").is_none(), "it closes");
    }

    #[test]
    fn the_map_of_an_edit_fills_the_screen() {
        let tiles = |all: Vec<Command>| {
            let tiles = all.into_iter().filter_map(|command| match command {
                Command::Tiles(tiles) => Some(tiles.len()),
                _ => None,
            });
            tiles.sum::<usize>()
        };
        let mut rt = runtime();
        open_edits(&mut rt);
        let mut page = edits_page([9], None);
        let here = page.edits[0].bounds.unwrap();
        // About as large as a country, so farther out than where doors are looked for.
        page.edits[0].bounds = Some(pinhole_core::data::Bounds {
            north: here.north + 4.0,
            east: here.east + 4.0,
            ..here
        });
        tell(&mut rt, News::Edits(Wish::Newest, Answer::Edits(Ok(page))));
        settle(&mut rt);
        tap(&mut rt, "edit-9");
        settle(&mut rt);
        commands(&rt);
        tap(&mut rt, "expand-edit-map");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::EditMap(9));
        assert_eq!(rt.state.map_size, (390.0, 844.0));
        assert!(tiles(commands(&rt)) > 0);
        let start = rt.state.map;
        assert!(start.zoom < FARTHEST);
        let corner = Location {
            lat: here.north + 4.0,
            lon: here.west,
        };
        let (x, y) = start.position(rt.state.map_size, corner);
        assert!(x > 0.0 && y > 60.0, "{x}, {y}: below the way back");

        // A little closer, without a jump.
        rt.update(|s, _| s.pinch_map(Some((195.0, 422.0)), 0.5));
        let closer = rt.state.map.zoom - start.zoom;
        assert!((0.5..0.7).contains(&closer), "{closer}");
        rt.update(|s, _| s.pinch_map(None, 0.0));
        // The map stays where it is when the window changes.
        let moved = rt.state.map;
        rt.update(|s, _| s.size_edit_map(9, (844.0, 390.0), 60.0));
        assert_eq!(rt.state.map, moved);

        rt.state.tiles.clear();
        commands(&rt);
        tap(&mut rt, "edit-map-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Edit(9));
        assert!(tiles(commands(&rt)) > 0, "the small map is complete again");
    }

    #[test]
    fn an_edit_leads_to_its_photo_and_back() {
        let mut rt = runtime();
        open_edits(&mut rt);
        let mut page = edits_page([9], None);
        page.edits[0].source = Some(EditSource {
            walk_id: "a".into(),
            ticket_id: "t2".into(),
        });
        tell(&mut rt, News::Edits(Wish::Newest, Answer::Edits(Ok(page))));
        settle(&mut rt);
        tap(&mut rt, "edit-9");
        settle(&mut rt);
        assert!(rt.find("made-with").is_some() && rt.find("open-source").is_none());
        tap(&mut rt, "edit-menu");
        settle(&mut rt);
        commands(&rt);
        tap(&mut rt, "open-source");
        settle(&mut rt);
        // It was published from another phone.
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("not on this phone")
        );
        commands(&rt);
        // News about the list must not make the worker forget what the edit below waits for.
        rt.state.refresh_edits();
        assert_eq!(wishes(&rt), [[Wish::Detail(9), Wish::Newest]]);

        let mut walk = checkable();
        walk.tickets[2].state = TicketState::Sent;
        walk.tickets[2].map_url = Some("https://example.org/node/1".into());
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        tell(&mut rt, server(walk.clone()));
        tap(&mut rt, "edit-menu");
        settle(&mut rt);
        tap(&mut rt, "open-source");
        settle(&mut rt);
        assert!(rt.find("open-map").is_some());
        assert!(
            rt.find("photo-remaining").is_none(),
            "nobody checks the walk now"
        );
        let large = |all: &[Command]| {
            let is_large = |c: &&Command| matches!(c, Command::Enlarge(_));
            all.iter().filter(is_large).count()
        };
        assert_eq!(large(&commands(&rt)), 1, "only this photo");
        tell(&mut rt, server(walk));
        assert_eq!(large(&commands(&rt)), 0, "only once");

        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Edit(9));
        assert!(rt.find("menu").is_none(), "it is closed again");
    }

    fn surveys(rt: &Runtime<State>) -> Vec<Option<Block>> {
        let blocks = commands(rt)
            .into_iter()
            .filter_map(|command| match command {
                Command::Survey(block) => Some(block),
                _ => None,
            });
        blocks.collect()
    }

    fn open_stale(rt: &mut Runtime<State>) {
        for key in ["settings", "open-stale"] {
            reach(rt, key);
        }
        assert_eq!(*rt.state.pages.top(), Page::Stale);
    }

    fn at(location: Location) -> News {
        News::Located(Fix::At {
            location,
            accuracy_m: 10.0,
        })
    }

    const HERE: Location = Location {
        lat: 52.5,
        lon: 3.5,
    };

    #[test]
    fn places_to_update_from_a_finished_inbox() {
        let mut rt = runtime();
        tell(&mut rt, everything(Vec::new(), Vec::new()));
        settle(&mut rt);
        assert!(rt.find("inbox-stale").is_none());

        let mut walk = checkable();
        for ticket in &mut walk.tickets {
            ticket.state = TicketState::Sent;
        }
        tell(&mut rt, server(walk));
        settle(&mut rt);
        reach(&mut rt, "inbox-stale");
        assert_eq!(*rt.state.pages.top(), Page::Stale);
        reach(&mut rt, "stale-back");
        assert_eq!(*rt.state.pages.top(), Page::Home);

        tell(&mut rt, guest());
        settle(&mut rt);
        assert!(rt.find("nothing").is_some());
        assert!(rt.find("inbox-stale").is_none());
    }

    #[test]
    fn a_finished_inbox_is_in_the_middle_and_fits_or_scrolls() {
        for size in [(360.0, 640.0), (411.0, 914.0), (1280.0, 800.0)] {
            for scale in [1.0, 2.0] {
                let at = format!("{size:?}, {scale}");
                let mut rt = runtime_of(size);
                rt.set_safe_area([32.0, 0.0, 20.0, 0.0]);
                rt.set_system_text_scale(scale);
                let mut walk = checkable();
                for ticket in &mut walk.tickets {
                    ticket.state = TicketState::Sent;
                }
                tell(&mut rt, server(walk));
                settle(&mut rt);
                let [x, _, width, _] = place_of(&rt, "inbox-stale");
                let middle = x + width / 2.0;
                assert!((middle - size.0 / 2.0).abs() < 1.0, "{middle} at {at}");
                assert!(x >= 16.0, "{x} at {at}");
                // Everyone has to be able to read whose map is behind it.
                let [x, _, width, _] = place_of(&rt, "map-credit");
                assert!(x + width <= place_of(&rt, "add")[0], "at {at}");
                rt.update(|_, tx| tx.scroll_to_y("nothing", 1.0e6));
                settle(&mut rt);
                let (button, add) = (ends(&rt, "inbox-stale"), ends(&rt, "add"));
                assert!(button.1 <= add.0, "{button:?} {add:?} at {at}");
                // The other lists have no map.
                switch(&mut rt, 2);
                assert!(rt.find("nothing").is_some() && rt.find("town").is_none());
            }
        }
    }

    #[test]
    fn places_to_update_need_an_account() {
        let mut rt = runtime();
        tell(&mut rt, guest());
        tap(&mut rt, "settings");
        settle(&mut rt);
        assert!(rt.find("open-stale").is_none());
        rt.update(|s, tx| s.open_stale(tx));
        assert_eq!(*rt.state.pages.top(), Page::Settings);
    }

    #[test]
    fn the_map_of_old_places_begins_where_the_mapper_is() {
        let mut rt = runtime();
        open_stale(&mut rt);
        let asked = commands(&rt);
        assert!(asked.iter().any(|c| matches!(c, Command::Locate(true))));
        let is_survey = |c: &Command| matches!(c, Command::Survey(_));
        assert!(!asked.iter().any(is_survey), "the map may still move");
        tell(&mut rt, at(HERE));
        settle(&mut rt);
        assert_eq!(rt.state.map.centre, HERE);
        assert!(rt.find("here").is_some());
        let block = surveys(&rt)[0].unwrap();

        let shops = vec![shop(1, HERE, 900), shop(2, HERE, 3)];
        tell(&mut rt, News::Surveyed(block, Ok(shops)));
        settle(&mut rt);
        assert!(rt.find("stale-node/1").is_some());
        assert!(rt.find("stale-node/2").is_none(), "changed 3 days ago");
        // The mapper walks on, and the map stays.
        let there = Location {
            lat: HERE.lat + 0.0005,
            ..HERE
        };
        tell(&mut rt, at(there));
        assert_eq!(rt.state.map.centre, HERE);
        assert!(surveys(&rt).is_empty(), "all of it is known");
        tap(&mut rt, "locate");
        assert_eq!(rt.state.map.centre, there);

        tap(&mut rt, "stale-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Settings);
        let ended = commands(&rt);
        assert!(ended.iter().any(|c| matches!(c, Command::Locate(false))));
    }

    #[test]
    fn the_mapper_says_how_old_places_have_to_be() {
        let mut rt = runtime();
        open_stale(&mut rt);
        tell(&mut rt, at(HERE));
        settle(&mut rt);
        let block = surveys(&rt)[0].unwrap();
        let beside = |n: f64| Location {
            lat: HERE.lat + 0.0005 * n,
            ..HERE
        };
        let shops = [(1, 100), (2, 400), (3, 1200)];
        let shops = shops.map(|(id, days)| shop(id, beside(id as f64), days));
        tell(&mut rt, News::Surveyed(block, Ok(shops.into())));
        rt.update(|s, _| s.survey.chosen = Some("node/1".parse().unwrap()));
        settle(&mut rt);
        let pins = |rt: &Runtime<State>| {
            [1, 2, 3].map(|id| rt.find(&format!("stale-node/{id}")).is_some())
        };
        let chosen = |rt: &Runtime<State>| {
            let all = commands(rt).into_iter();
            all.filter_map(|command| match command {
                Command::ShowFrom(age) => Some(age),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        assert_eq!(pins(&rt), [true; 3]);

        tap(&mut rt, "open-ages");
        settle(&mut rt);
        assert!(rt.find("stale-card").is_none(), "it would be in the way");
        // A finger takes the handle from the first stop to the second.
        let [left, top, width, height] = rt.presented("ages-bar").unwrap().0;
        let y = top + height / 2.0;
        rt.pointer_down(left + width / 6.0, y);
        rt.pointer_move(left + width / 2.0, y);
        rt.pointer_up(left + width / 2.0, y);
        settle(&mut rt);
        assert_eq!(pins(&rt), [false, true, true]);
        assert_eq!(chosen(&rt), [Age::Years]);
        let said = rt.accessibility_json().to_string();
        assert!(said.contains("2 of 3 places here"), "{said}");

        tap(&mut rt, "ages-bar-2");
        settle(&mut rt);
        assert_eq!(pins(&rt), [false, false, true]);
        assert_eq!(chosen(&rt), [Age::Long]);

        // The way back only closes the drawer, which is in front of it.
        tap(&mut rt, "stale-back");
        settle(&mut rt);
        assert!(rt.find("ages-drawer").is_none());
        assert_eq!(*rt.state.pages.top(), Page::Stale);
        assert_eq!(pins(&rt), [false, false, true], "it stays like that");
        let said = rt.accessibility_json().to_string();
        assert!(said.contains("1 place unchanged for 3 years"), "{said}");
    }

    #[test]
    fn what_the_mapper_publishes_is_no_old_place_any_more() {
        let mut rt = runtime();
        open_stale(&mut rt);
        tell(&mut rt, at(HERE));
        settle(&mut rt);
        let block = surveys(&rt)[0].unwrap();
        let there = Location {
            lat: HERE.lat + 0.0005,
            ..HERE
        };
        let shops = || Ok(vec![shop(1, HERE, 900), shop(2, there, 900)]);
        tell(&mut rt, News::Surveyed(block, shops()));
        rt.update(|s, _| s.survey.chosen = Some("node/1".parse().unwrap()));
        settle(&mut rt);
        assert!(rt.find("stale-card").is_some());

        tell(&mut rt, News::Published(vec!["node/1".parse().unwrap()]));
        settle(&mut rt);
        assert!(rt.find("stale-node/1").is_none() && rt.find("stale-card").is_none());
        assert!(rt.find("stale-node/2").is_some());
        assert!(surveys(&rt).is_empty(), "nobody has to be asked for that");
        // Overpass has not heard of it yet.
        tell(&mut rt, News::Surveyed(block, shops()));
        settle(&mut rt);
        assert!(rt.find("stale-node/1").is_none());
        assert!(rt.find("stale-node/2").is_some());
    }

    #[test]
    fn without_a_position_the_map_begins_at_the_last_photo_or_in_minsk() {
        let mut rt = runtime();
        open_stale(&mut rt);
        assert_eq!(rt.state.map.centre.lat, 53.9023);
        tell(&mut rt, News::Located(Fix::Refused));
        assert!(surveys(&rt)[0].is_some(), "it works all the same");
        assert_eq!(rt.state.notice, None, "nobody asked");
        tap(&mut rt, "locate");
        tell(&mut rt, News::Located(Fix::Refused));
        assert!(rt.state.notice.is_some());
        tap(&mut rt, "stale-back");
        settle(&mut rt);

        let mut walk = detail("a", 2);
        walk.tickets[0].location = Some(HERE);
        walk.tickets[0].photos[0].captured_local = Some("2026-12-31T10:00:00".into());
        let mut example = example(TicketState::Sent);
        example.tickets[0].location = Some(Location { lat: 1.0, lon: 2.0 });
        example.tickets[0].photos[0].captured_local = Some("2027-01-01T10:00:00".into());
        tell(&mut rt, everything(vec![walk, example], Vec::new()));
        tap(&mut rt, "open-stale");
        settle(&mut rt);
        assert_eq!(rt.state.map.centre, HERE);
    }

    #[test]
    fn a_map_that_the_mapper_moves_stays_there() {
        let mut rt = runtime();
        open_stale(&mut rt);
        rt.update(|s, _| s.pinch_stale(Some((195.0, 422.0)), 0.2));
        rt.update(|s, _| s.pinch_stale(None, 0.0));
        let moved = rt.state.map;
        assert!(surveys(&rt)[0].is_some(), "nobody waits for Android");
        tell(&mut rt, at(HERE));
        assert_eq!(rt.state.map, moved);
        // Farther out, nothing is asked for.
        rt.update(|s, _| s.pinch_stale(Some((195.0, 422.0)), -0.8));
        assert_eq!(surveys(&rt).last(), Some(&None));
        assert_eq!(rt.state.stale_status(), crate::stale::Status::TooFar);
    }

    #[test]
    fn an_old_place_says_when_it_was_changed() {
        for scale in [1.0, 2.0] {
            let mut rt = small_phone(scale);
            reach(&mut rt, "photo-back");
            open_stale(&mut rt);
            tell(&mut rt, at(HERE));
            settle(&mut rt);
            let block = surveys(&rt)[0].unwrap();
            let found = News::Surveyed(block, Ok(vec![shop(1, HERE, 900)]));
            tell(&mut rt, found);
            settle(&mut rt);
            let (w, h) = rt.state.map_size;
            let touch = |rt: &mut Runtime<State>, x, y| {
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                settle(rt);
            };
            touch(&mut rt, w / 2.0, h / 2.0);
            let (top, _) = ends(&rt, "stale-card");
            let (_, above) = ends(&rt, "stale-back");
            assert!(top >= above, "{top} is below {above}");
            let said = rt.accessibility_json().to_string();
            assert!(said.contains("Last changed 2 years ago, on "), "{said}");
            // Beside the card, however wide it is.
            touch(&mut rt, w - 5.0, h / 2.0);
            assert!(rt.find("stale-card").is_none());
        }
    }

    #[test]
    fn an_untouched_tag_opens_directly_beside_photo_suggestions() {
        let mut rt = runtime();
        let mut walk = checkable();
        walk.tickets[0]
            .place
            .as_mut()
            .unwrap()
            .tags
            .insert("addr:street".into(), "Sea Lane".into());
        tell(&mut rt, server(walk));
        settle(&mut rt);
        reach(&mut rt, "ticket-t0");
        assert!(rt.find("tick-name").is_some());
        assert!(rt.find("tick-addr:street").is_none());
        reach(&mut rt, "detail-addr:street");
        assert_eq!(rt.state.edits[0].text, "Sea Lane");
        rt.update(|s, _| s.edits[0] = TextEdit::new("Sea Road"));
        reach(&mut rt, "save-edit");
        assert!(matches!(&sent(&rt)[..], [Act::Decide(change)]
            if change.key == "addr:street" && change.value.as_deref() == Some("Sea Road")));
        assert!(rt.find("tick-name").is_some());
    }

    #[test]
    fn editing_a_pin_stays_out_of_the_inbox_and_undo_reopens_it() {
        use pinhole_core::record::{Reader, Record};
        let mut rt = runtime();
        open_pin(&mut rt);
        reach(&mut rt, "edit-place");
        let place = commands(&rt)
            .into_iter()
            .find_map(|cmd| match cmd {
                Command::EditPlace(place) => Some(place),
                _ => None,
            })
            .unwrap();
        let mut record = Record::map_edit("draft".into(), place, 1);
        let mut walk = detail(WITHOUT_PHOTO, 1);
        walk.tickets = vec![record.view(Reader::None, false)];
        tell(&mut rt, server(walk));
        tell(&mut rt, News::Editing("draft".into()));
        settle(&mut rt);
        assert_eq!(rt.state.all_tickets().count(), 0);
        assert!(!rt.state.can_publish("draft"));
        reach(&mut rt, "detail-name");
        assert_eq!(rt.state.edits[0].text, "Tea");
        rt.update(|s, _| s.edits[0] = TextEdit::new("Tea Room"));
        reach(&mut rt, "save-edit");
        let acts = sent(&rt);
        let [Act::Decide(change)] = &acts[..] else {
            panic!("{acts:?}")
        };
        record.decide(change, 2).unwrap();
        tell(
            &mut rt,
            News::Saved(Box::new(record.view(Reader::None, false))),
        );
        settle(&mut rt);
        assert!(rt.state.can_publish("draft"));
        reach(&mut rt, "photo-back");
        assert!(rt.find("remove-place").is_none());
        reach(&mut rt, "drafts");
        reach(&mut rt, "draft-draft");
        tap(&mut rt, "done");
        assert_eq!(*rt.state.pages.top(), Page::Stale);
        pass(&mut rt, 1.0);
        tap(&mut rt, "stale-undo-draft");
        assert_eq!(take_back(&mut rt), 1);
        settle(&mut rt);
        reach(&mut rt, "detail-name");
        assert_eq!(rt.state.edits[0].text, "Tea Room");
        reach(&mut rt, "cancel-edit");
        reach(&mut rt, "photo-menu");
        reach(&mut rt, "discard");
        reach(&mut rt, "confirm");
        assert_eq!(sent(&rt), [Act::Remove]);
        assert_eq!(*rt.state.pages.top(), Page::Stale);
        assert!(rt.find("drafts").is_none());
    }

    fn open_pin(rt: &mut Runtime<State>) -> Block {
        open_stale(rt);
        tell(rt, at(HERE));
        settle(rt);
        let block = surveys(rt)[0].unwrap();
        tell(rt, News::Surveyed(block, Ok(vec![shop(1, HERE, 900)])));
        rt.update(|s, _| s.survey.chosen = Some("node/1".parse().unwrap()));
        settle(rt);
        block
    }

    /// Opens the page about removing a place, after its card.
    fn open_removal(rt: &mut Runtime<State>) -> Block {
        let block = open_pin(rt);
        reach(rt, "remove-place");
        assert_eq!(*rt.state.pages.top(), Page::Removal);
        block
    }

    #[test]
    fn a_place_is_removed_from_its_card_and_can_be_taken_back() {
        let mut rt = runtime();
        open_removal(&mut rt);
        let said = rt.accessibility_json().to_string();
        for tag in ["name, Removed: Tea", "shop, Removed: tea"] {
            assert!(said.contains(tag), "{said}");
        }
        tap(&mut rt, "keep");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Stale);
        let is_hold = |command: &Command| matches!(command, Command::Hold(_));
        assert!(!commands(&rt).iter().any(is_hold));

        reach(&mut rt, "remove-place");
        tap(&mut rt, "remove-now");
        pass(&mut rt, 1.0);
        assert_eq!(*rt.state.pages.top(), Page::Stale);
        let object = "node/1".parse().unwrap();
        assert!(rt.state.is_going(object) && rt.find("stale-card").is_none());
        let held = commands(&rt).into_iter().find_map(|command| match command {
            Command::Hold(decided) => Some(decided),
            _ => None,
        });
        let held = held.unwrap();
        assert!(matches!(&held.act, Act::RemovePlace(place) if place.object == object));
        let undo = format!("stale-undo-{}", held.ticket_id);
        tap(&mut rt, &undo);
        tell(&mut rt, News::TakenBack(held.id));
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Removal);
        assert!(!rt.state.is_going(object));

        // This time, it is sent.
        tap(&mut rt, "remove-now");
        pass(&mut rt, 7.0);
        let is_release = |command: &Command| matches!(command, Command::Release(_));
        assert!(commands(&rt).iter().any(is_release));
        assert!(rt.state.is_going(object) && rt.find("locate").is_some());
        tell(&mut rt, News::Published(vec![object]));
        assert!(rt.find("stale-node/1").is_none());
    }

    #[test]
    fn removing_a_place_needs_an_account_and_is_explained_once() {
        let mut rt = runtime();
        rt.state.knows_publishing = false;
        open_removal(&mut rt);
        // OpenStreetMap ended the permission in the meantime.
        tell(&mut rt, accounts(4, "anna", false, true));
        tap(&mut rt, "remove-now");
        settle(&mut rt);
        assert!(matches!(rt.state.ask, Some(Ask::SignIn(_))));
        tap(&mut rt, "confirm");
        let is_sign_in = |command: &Command| matches!(command, Command::SignIn(_));
        assert!(commands(&rt).iter().any(is_sign_in));
        tell(&mut rt, signed("anna"));
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Removal);
        tap(&mut rt, "remove-now");
        settle(&mut rt);
        assert!(matches!(rt.state.ask, Some(Ask::Publish(_))));
        assert!(rt.state.held.is_empty());
        tap(&mut rt, "confirm");
        assert_eq!(rt.state.held.len(), 1);
        assert!(rt.state.knows_publishing);
    }

    #[test]
    fn a_place_that_stays_on_the_map_says_why_and_is_looked_at_again() {
        let mut rt = runtime();
        let block = open_removal(&mut rt);
        tap(&mut rt, "remove-now");
        pass(&mut rt, 7.0);
        assert!(surveys(&rt).is_empty());
        let place = shop(1, HERE, 900).place;
        tell(
            &mut rt,
            News::NotRemoved(place, "Someone else has changed it."),
        );
        let notice = rt.state.notice.clone().unwrap();
        assert!(notice.starts_with("Tea is still on the map."), "{notice}");
        let again = surveys(&rt)[0].unwrap();
        assert!(again.bounds().south >= block.bounds().south);
    }

    #[test]
    fn what_goes_with_a_place_fits_or_scrolls_at_every_text_size() {
        for scale in [1.0, 2.0] {
            let mut rt = small_phone(scale);
            reach(&mut rt, "photo-back");
            open_removal(&mut rt);
            reach(&mut rt, "remove-now");
            assert_eq!(*rt.state.pages.top(), Page::Stale);
        }
    }
}
