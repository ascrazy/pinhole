//! What the app knows, and how news from the worker changes it.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
};

use osm_companion_api::{
    AnswerPlace, Change, Decide, Decision, Location, ObjectId, Photo, Place, PlaceAnswer, Sent,
    SetLocation, Ticket, TicketState, Walk, WalkDetail,
};
use rune::{
    App, AppHandle, AppSpec, Cx, El, Image, ImageCache, PhotoPickerOptions, TextEdit, Tx,
    tok::{self, Theme},
};
use rune_kit::{Kit, NavigationPage, NavigationStack, NavigationStackState};

use crate::{
    map::{FARTHEST, TileId, View},
    outbox::new_id,
    review::{self, Draft},
    screens::{map, photo, send, walk, walks},
    server::{self, Act},
    worker::{Command, LocalPhoto, News, Status, Worker},
};

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Walks,
    Walk(String),
    Photo { walk_id: String, ticket_id: String },
    Map { ticket_id: String, what: Point },
    Send(String),
}

/// How far sending a walk has come.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Sending {
    /// The mapper looks at what would be sent.
    #[default]
    Preview,
    OnTheWay,
    Done(Sent),
    Failed(String),
}

/// What the mapper shows on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// Where the photo was taken.
    Photo,
    /// Where a new place goes.
    NewPlace,
    /// Which of the places it is.
    Existing,
}

/// The part of the photo that the photo screen shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    /// Where the facts are.
    #[default]
    Facts,
    Whole,
    /// One fact, by its number.
    Fact(usize),
}

pub struct State {
    pub pages: NavigationStackState<Page>,
    commands: Sender<Command>,
    /// Taken by the worker when the app starts.
    start: Option<(Receiver<Command>, AppHandle<State>)>,
    images: Option<ImageCache>,
    /// By the photo's hash.
    pub thumbnails: HashMap<String, Image>,
    /// The last few photos on the photo screen, by hash.
    pub large: Vec<(String, Image)>,
    pub look: Look,
    /// Walks shown by result. The others are in the order of their photos, so that nothing moves
    /// while the app works on them.
    pub sorted: HashSet<String>,
    /// The order in which the mapper checks the photos.
    order: Vec<String>,
    /// How many decisions about a ticket are on their way to the server.
    unsaved: HashMap<String, usize>,
    /// The answer that the mapper is putting together.
    draft: Option<Draft>,
    /// The ticket whose place is being chosen again.
    pub choosing: Option<String>,
    /// The ticket whose place answer is on its way to the server.
    answering: Option<String>,
    /// The key of the change that is being written.
    pub editing: Option<String>,
    pub edit: TextEdit,
    pub filter: TextEdit,
    /// Everything around a ticket's photo.
    pub near: HashMap<String, Vec<Place>>,
    pub map: View,
    /// The map when the finger touched it.
    pub grabbed: View,
    /// Size of the map on the screen.
    pub map_size: (f32, f32),
    pub tiles: HashMap<TileId, Image>,
    pub sending: Sending,
    pub comment: TextEdit,
    pub walks: Vec<Walk>,
    pub details: HashMap<String, WalkDetail>,
    pub local: Vec<LocalPhoto>,
    /// Photos picked a moment ago that the worker is still copying, by walk.
    pub picked: HashMap<String, usize>,
    pub offline: Option<String>,
    pub notice: Option<String>,
}

impl State {
    pub fn new(handle: AppHandle<State>) -> Self {
        let (commands, receiver) = channel();
        Self {
            pages: NavigationStackState::new(Page::Walks),
            commands,
            start: Some((receiver, handle)),
            images: None,
            thumbnails: HashMap::new(),
            large: Vec::new(),
            look: Look::default(),
            sorted: HashSet::new(),
            order: Vec::new(),
            unsaved: HashMap::new(),
            draft: None,
            choosing: None,
            answering: None,
            editing: None,
            edit: TextEdit::default(),
            filter: TextEdit::default(),
            near: HashMap::new(),
            map: View::default(),
            grabbed: View::default(),
            map_size: (0.0, 0.0),
            tiles: HashMap::new(),
            sending: Sending::default(),
            comment: TextEdit::default(),
            walks: Vec::new(),
            details: HashMap::new(),
            local: Vec::new(),
            picked: HashMap::new(),
            offline: None,
            notice: None,
        }
    }

    pub fn send(&self, command: Command) {
        // Fails only while the app is closing.
        let _ = self.commands.send(command);
    }

    pub fn open_walk(&mut self, walk_id: String, tx: &mut Tx) {
        // A second tap while the page slides in must not open it twice.
        if *self.pages.top() == Page::Walks {
            self.send(Command::Show(Some(walk_id.clone())));
            self.sorted.remove(&walk_id);
            self.sort_if_ready(&walk_id);
            NavigationStack::push(&mut self.pages, Page::Walk(walk_id), tx);
        }
    }

    /// Whether the app is done with every photo of a walk.
    pub fn is_ready(&self, walk_id: &str) -> bool {
        let tickets = self.tickets(walk_id);
        !tickets.is_empty()
            && self.left_to_upload(walk_id) == 0
            && tickets
                .iter()
                .all(|t| t.state != TicketState::Working || t.stuck)
    }

    fn sort_if_ready(&mut self, walk_id: &str) {
        if self.is_ready(walk_id) {
            self.sorted.insert(walk_id.to_owned());
        }
    }

    pub fn open_photo(&mut self, ticket_id: String, tx: &mut Tx) {
        if let Page::Walk(walk_id) = self.pages.top().clone() {
            self.order = review::order(self.tickets(&walk_id));
            self.show_photo(walk_id, ticket_id, tx);
        }
    }

    fn show_photo(&mut self, walk_id: String, ticket_id: String, tx: &mut Tx) {
        let Some(ticket) = self.ticket(&walk_id, &ticket_id) else {
            return;
        };
        // The following one is fetched already, because it is probably next.
        let after = review::next(self.tickets(&walk_id), &self.order, Some(&ticket_id));
        let photos: Vec<_> = [Some(ticket), after]
            .into_iter()
            .flatten()
            .filter_map(|ticket| ticket.photos.first())
            .map(|photo| (photo.sha256.clone(), photo.id.clone()))
            .collect();
        for (sha256, photo_id) in photos {
            if !self.large.iter().any(|(known, _)| *known == sha256) {
                self.send(Command::Enlarge { sha256, photo_id });
            }
        }
        self.look = Look::default();
        self.forget_inputs();
        NavigationStack::push(&mut self.pages, Page::Photo { walk_id, ticket_id }, tx);
    }

    fn forget_inputs(&mut self) {
        self.draft = None;
        self.choosing = None;
        self.editing = None;
        self.filter = TextEdit::default();
    }

    /// Opens the photo that is to be checked next, or goes back to the walk after the last one.
    pub fn next_photo(&mut self, tx: &mut Tx) {
        let (walk_id, current) = match self.pages.top().clone() {
            Page::Photo { walk_id, ticket_id } => (walk_id, Some(ticket_id)),
            Page::Walk(walk_id) => {
                self.order = review::order(self.tickets(&walk_id));
                (walk_id, None)
            }
            _ => return,
        };
        let next = review::next(self.tickets(&walk_id), &self.order, current.as_deref());
        match next.map(|ticket| ticket.id.clone()) {
            Some(ticket_id) => self.show_photo(walk_id, ticket_id, tx),
            None if current.is_some() => self.back(tx),
            None => {}
        }
    }

    /// Ends the slide between pages. True if something changed.
    fn poll(&mut self, now: f64) -> bool {
        let changed = self.pages.poll(now);
        self.tidy_pages();
        changed
    }

    /// Once the next photo has slid over the last one, the way back leads to the walk again.
    fn tidy_pages(&mut self) {
        let is_photo = |page: &&Page| matches!(page, Page::Photo { .. });
        let resting = !self.pages.is_transitioning() && !self.pages.is_swiping();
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
        if let Some(left) = NavigationStack::pop(&mut self.pages, tx) {
            self.left(&left);
        }
    }

    fn left(&mut self, page: &Page) {
        if matches!(page, Page::Walk(_)) {
            self.send(Command::Show(None));
        }
        if matches!(page, Page::Photo { .. }) {
            self.forget_inputs();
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
        self.unsaved.contains_key(ticket_id)
    }

    fn act(&mut self, ticket_id: &str, act: Act) {
        let Some(ticket) = self.any_ticket(ticket_id) else {
            return;
        };
        let revision = ticket.revision;
        *self.unsaved.entry(ticket_id.to_owned()).or_default() += 1;
        self.notice = None;
        self.send(Command::Act {
            ticket_id: ticket_id.to_owned(),
            revision,
            act,
        });
    }

    fn acted(&mut self, ticket_id: &str) {
        if let Some(count) = self.unsaved.get_mut(ticket_id) {
            *count -= 1;
            if *count == 0 {
                self.unsaved.remove(ticket_id);
            }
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
            let Some(change) = self
                .any_ticket_mut(ticket_id)
                .and_then(|ticket| ticket.changes.iter_mut().find(|change| change.key == *key))
            else {
                continue;
            };
            if change.decision == decision && value.is_none() {
                continue;
            }
            change.decision = decision;
            if value.is_some() {
                change.value = value.map(str::to_owned);
            }
            self.act(
                ticket_id,
                Act::Decide(Decide {
                    expected_revision: 0,
                    key: key.clone(),
                    decision,
                    value: value.map(str::to_owned),
                }),
            );
        }
    }

    /// Starts writing another value for a change.
    pub fn start_editing(&mut self, change: &Change) {
        self.editing = Some(change.key.clone());
        self.edit = TextEdit::new(change.value.clone().unwrap_or_default());
    }

    pub fn save_edit(&mut self, ticket_id: &str) {
        let value = self.edit.text.trim().to_owned();
        if let Some(key) = self.editing.take().filter(|_| !value.is_empty()) {
            self.decide(ticket_id, &[key], Decision::Accepted, Some(&value));
        }
    }

    /// Finishes a photo and opens the next one.
    pub fn finish(&mut self, ticket_id: &str, act: Act, tx: &mut Tx) {
        let state = match act {
            Act::Done => TicketState::Ready,
            Act::Skip => TicketState::Skipped,
            _ => return,
        };
        self.act(ticket_id, act);
        if let Some(ticket) = self.any_ticket_mut(ticket_id) {
            ticket.state = state;
        }
        self.next_photo(tx);
    }

    pub fn reopen(&mut self, ticket_id: &str) {
        self.act(ticket_id, Act::Reopen);
    }

    /// The answer on the screen: what the mapper chose so far, or the suggestion.
    pub fn draft(&self, ticket: &Ticket) -> Draft {
        match &self.draft {
            Some(draft) if draft.ticket_id == ticket.id => draft.clone(),
            _ => Draft::new(ticket),
        }
    }

    pub fn change_draft(&mut self, ticket_id: &str, change: impl FnOnce(&mut Draft)) {
        if let Some(mut draft) = self.any_ticket(ticket_id).map(|ticket| self.draft(ticket)) {
            change(&mut draft);
            self.draft = Some(draft);
        }
    }

    pub fn choose_place(&mut self, ticket_id: &str, object: ObjectId) {
        self.change_draft(ticket_id, |draft| {
            draft.choose(object);
            draft.all_places = false;
        });
        self.filter = TextEdit::default();
    }

    pub fn forget_draft(&mut self) {
        self.draft = None;
        self.filter = TextEdit::default();
    }

    /// Asks for every place nearby, once.
    pub fn look_around(&mut self, ticket_id: &str) {
        if !self.near.contains_key(ticket_id) {
            self.send(Command::Places(ticket_id.to_owned()));
        }
    }

    /// Sends the answer, or lets the mapper set the position of a new place first.
    pub fn answer(&mut self, ticket_id: &str, tx: &mut Tx) {
        let Some(ticket) = self.any_ticket(ticket_id) else {
            return;
        };
        let draft = self.draft(ticket);
        if draft.missing().is_some() || self.is_saving(ticket_id) {
            return;
        }
        if draft.answer == Some(PlaceAnswer::New) {
            self.open_map(ticket_id, Point::NewPlace, tx);
        } else {
            self.send_answer(ticket_id, &draft, None);
        }
    }

    fn send_answer(&mut self, ticket_id: &str, draft: &Draft, location: Option<Location>) {
        let Some(answer) = draft.answer else { return };
        let place = AnswerPlace {
            expected_revision: 0,
            answer,
            object: draft.object.filter(|_| answer != PlaceAnswer::New),
            location,
            kind: draft.kind.clone().filter(|_| draft.needs_kind()),
        };
        self.answering = Some(ticket_id.to_owned());
        self.act(ticket_id, Act::Place(place));
        self.look = Look::default();
    }

    pub fn open_map(&mut self, ticket_id: &str, what: Point, tx: &mut Tx) {
        let Some(ticket) = self.any_ticket(ticket_id) else {
            return;
        };
        let before = ticket.place.as_ref().filter(|place| place.object.is_none());
        let start = before
            .and_then(|place| place.location)
            .filter(|_| what == Point::NewPlace)
            .or(ticket.location)
            // Photos of one walk are close together.
            .or_else(|| self.neighbour(ticket_id));
        self.map = View {
            centre: start.unwrap_or(self.map.centre),
            zoom: match (start, what) {
                (None, _) => FARTHEST,
                (_, Point::Existing) => 17,
                _ => 18,
            },
        };
        self.look_around(ticket_id);
        self.want_tiles();
        let ticket_id = ticket_id.to_owned();
        NavigationStack::push(&mut self.pages, Page::Map { ticket_id, what }, tx);
    }

    /// Where another photo of the same walk was taken.
    fn neighbour(&self, ticket_id: &str) -> Option<Location> {
        let has = |detail: &&WalkDetail| detail.tickets.iter().any(|t| t.id == ticket_id);
        let walk = self.details.values().find(has)?;
        walk.tickets.iter().find_map(|ticket| ticket.location)
    }

    /// Moves the map, and fetches what comes into view.
    pub fn move_map(&mut self, view: View) {
        self.map = view;
        self.want_tiles();
    }

    pub fn want_tiles(&mut self) {
        let shown = self.map.tiles(self.map_size);
        // Far more than one screen needs.
        if self.tiles.len() > 150 {
            self.tiles
                .retain(|tile, _| shown.iter().any(|(shown, ..)| shown == tile));
        }
        let missing = shown
            .into_iter()
            .map(|(tile, ..)| tile)
            .filter(|tile| !self.tiles.contains_key(tile))
            .collect();
        self.send(Command::Tiles(missing));
    }

    /// Shows what would be sent.
    pub fn open_send(&mut self, walk_id: &str, tx: &mut Tx) {
        let detail = self.details.get(walk_id);
        let comment = detail.and_then(|detail| detail.comment.clone());
        self.comment = TextEdit::new(comment.unwrap_or_default());
        self.sending = Sending::Preview;
        NavigationStack::push(&mut self.pages, Page::Send(walk_id.to_owned()), tx);
    }

    pub fn send_walk(&mut self, walk_id: &str) {
        // Line breaks are not allowed in a comment.
        let words: Vec<_> = self.comment.text.split_whitespace().collect();
        let comment = words.join(" ");
        if self.sending == Sending::OnTheWay || comment.is_empty() {
            return;
        }
        self.sending = Sending::OnTheWay;
        self.send(Command::Send {
            walk_id: walk_id.to_owned(),
            comment,
        });
    }

    /// Uses the middle of the map.
    pub fn use_position(&mut self, tx: &mut Tx) {
        let Page::Map { ticket_id, what } = self.pages.top().clone() else {
            return;
        };
        let Some(ticket) = self.any_ticket(&ticket_id) else {
            return;
        };
        match what {
            Point::NewPlace => {
                let draft = self.draft(ticket);
                self.send_answer(&ticket_id, &draft, Some(self.map.centre));
            }
            Point::Photo => {
                let location = SetLocation {
                    expected_revision: 0,
                    location: self.map.centre,
                };
                self.near.remove(&ticket_id);
                self.act(&ticket_id, Act::Locate(location));
            }
            // Chosen by tapping it.
            Point::Existing => {}
        }
        self.back(tx);
    }

    pub fn ticket(&self, walk_id: &str, ticket_id: &str) -> Option<&Ticket> {
        let tickets = &self.details.get(walk_id)?.tickets;
        tickets.iter().find(|ticket| ticket.id == ticket_id)
    }

    pub fn photos<'a>(&'a self, walk_id: &str) -> impl Iterator<Item = &'a Photo> + use<'a> {
        let tickets = self
            .details
            .get(walk_id)
            .into_iter()
            .flat_map(|detail| &detail.tickets);
        tickets.flat_map(|ticket| &ticket.photos)
    }

    pub fn apply(&mut self, news: News) {
        match news {
            News::Server {
                walks,
                details,
                local,
            } => {
                self.walks = walks;
                self.local = local;
                for detail in details {
                    self.put_detail(detail);
                }
            }
            News::Remembered(detail) => {
                if !self.details.contains_key(&detail.walk.id) {
                    self.put_detail(detail);
                }
            }
            News::Local { photos, added_to } => {
                self.local = photos;
                if let Some(walk_id) = added_to {
                    self.picked.remove(&walk_id);
                }
            }
            News::Thumbnail(sha256, bytes) => {
                if let Some(images) = &self.images {
                    self.thumbnails.insert(sha256, images.load(bytes));
                }
            }
            News::Large(sha256, bytes) => {
                if let Some(images) = &self.images {
                    self.large.push((sha256, images.load(bytes)));
                    // Each takes about 12 MB of memory.
                    if self.large.len() > 4 {
                        self.large.remove(0);
                    }
                }
            }
            News::Saved(ticket) => {
                let id = ticket.id.clone();
                self.acted(&id);
                if !self.is_saving(&id) {
                    if self.answering.take_if(|sent| *sent == id).is_some() {
                        self.choosing = None;
                        self.draft = None;
                    }
                    if let Some(known) = self.any_ticket_mut(&id) {
                        *known = ticket;
                    }
                }
            }
            News::NotSaved(ticket_id) => {
                self.answering.take_if(|sent| *sent == ticket_id);
                self.acted(&ticket_id);
            }
            News::Sent(result) => {
                self.sending = match result {
                    Ok(sent) => Sending::Done(sent),
                    Err(why) => Sending::Failed(why),
                };
            }
            News::Places(ticket_id, places) => {
                self.near.insert(ticket_id, places);
            }
            News::Tile(tile, bytes) => {
                if let Some(images) = &self.images {
                    self.tiles.insert(tile, images.load(bytes));
                }
            }
            News::Offline(why) => self.offline = why,
            News::Notice(text) => self.notice = Some(text),
        }
    }

    fn put_detail(&mut self, mut detail: WalkDetail) {
        let id = detail.walk.id.clone();
        // What the mapper decided a moment ago is newer than this answer.
        for ticket in &mut detail.tickets {
            if self.is_saving(&ticket.id)
                && let Some(known) = self.ticket(&id, &ticket.id)
            {
                *ticket = known.clone();
            }
        }
        let first = self.details.insert(id.clone(), detail).is_none();
        if first && matches!(self.pages.top(), Page::Walk(top) if *top == id) {
            self.sort_if_ready(&id);
        }
    }

    pub fn local<'a>(&'a self, walk_id: &str) -> impl Iterator<Item = &'a LocalPhoto> + use<'a> {
        let walk_id = walk_id.to_owned();
        self.local
            .iter()
            .filter(move |photo| photo.walk_id == walk_id)
    }

    /// Photos that still have to reach the server.
    pub fn left_to_upload(&self, walk_id: &str) -> usize {
        let local = self
            .local(walk_id)
            .filter(|photo| photo.status != Status::Uploaded);
        local.count() + self.picked.get(walk_id).copied().unwrap_or(0)
    }
}

/// Lets the mapper choose photos for a walk, or for a new one.
pub fn pick(tx: &mut Tx, walk_id: Option<String>) {
    tx.pick_photos(
        PhotoPickerOptions::new().unlimited(),
        move |s: &mut State, answer, tx| match answer {
            Ok(Some(photos)) => {
                let walk_id = walk_id.unwrap_or_else(new_id);
                s.notice = None;
                s.sorted.remove(&walk_id);
                *s.picked.entry(walk_id.clone()).or_default() += photos.len();
                s.send(Command::Add {
                    walk_id: walk_id.clone(),
                    photos,
                });
                s.open_walk(walk_id, tx);
            }
            Ok(None) => {}
            Err(error) => s.notice = Some(format!("The photo picker failed: {error}")),
        },
    );
}

/// What every screen needs to draw itself.
pub struct Ui {
    pub theme: Theme,
    pub kit: Kit,
    /// Width of the window.
    pub width: f32,
    /// Height of the on-screen keyboard, or 0.
    pub keyboard: f32,
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let ui = Ui {
        theme: tok::theme(dark),
        kit: Kit::neutral(dark),
        width: cx.window_size().0,
        keyboard: cx.keyboard_inset(),
    };
    let top = cx.safe_area()[0];
    NavigationStack::new("pages", &s.pages)
        .with_cx(cx)
        .page(|page| {
            let (key, title, content) = match page {
                Page::Walks => ("walks".to_owned(), "Walks", walks::screen(s, &ui)),
                Page::Walk(id) => (format!("walk-page-{id}"), "Walk", walk::screen(s, &ui, id)),
                Page::Photo { walk_id, ticket_id } => (
                    format!("photo-page-{ticket_id}"),
                    "Photo",
                    photo::screen(s, &ui, walk_id, ticket_id),
                ),
                Page::Send(id) => (format!("send-page-{id}"), "Send", send::screen(s, &ui, id)),
                Page::Map { ticket_id, what } => (
                    format!("map-page-{ticket_id}"),
                    "Map",
                    map::screen(s, &ui, ticket_id, *what),
                ),
            };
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
    match rune::dirs::AppDirs::new("osm-companion") {
        Some(dirs) => (dirs.data().to_owned(), dirs.cache().to_owned()),
        None => ("osm-companion".into(), "osm-companion/cache".into()),
    }
}

pub fn start() {
    let mut spec = AppSpec::new("OSM Companion", (390.0, 844.0), || unreachable!(), view);
    spec.setup = Some(|s: &mut State, waker| {
        s.images = Some(ImageCache::new(waker));
        if let Some((commands, handle)) = s.start.take() {
            let (files, cache) = folders();
            let tell = Arc::new(move |news| handle.update(move |s, _| s.apply(news)));
            let worker = Worker::new(server::ADDRESS, files, cache, tell);
            std::thread::spawn(move || worker.run(&commands));
        }
    });
    spec.poll = Some(|s: &mut State, _, tx: &mut Tx| s.poll(tx.clock()));
    let app = App::new(spec);
    let handle = app.handle();
    app.init(move || State::new(handle))
        .on_visibility(|s: &mut State, visible, _| s.send(Command::Visible(visible)))
        .run();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use osm_companion_api::Tags;
    use osm_companion_api::{
        Action, Area, Cover, Fact, Owner, ReadingState, Suggestion, TicketPlace,
    };
    use rune::{Env, Runtime};

    use super::*;

    const EVENING: &str = "2026-12-24T19:58:03";

    fn runtime() -> Runtime<State> {
        let app = App::new(AppSpec::new(
            "test",
            (390.0, 844.0),
            || unreachable!(),
            view,
        ));
        let env = Env {
            system_dark: false,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::new(app.handle()), view, (390.0, 844.0), env);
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
            }],
            reading: ReadingState::Waiting,
            problem: None,
            facts: vec![],
            stuck: false,
            suggestion: None,
            place: None,
            changes: vec![],
        };
        WalkDetail {
            walk: walk(id, photos),
            can_send: true,
            comment: Some("Survey".into()),
            tickets: (0..photos).map(ticket).collect(),
        }
    }

    fn local(walk_id: &str, n: u32, status: Status) -> LocalPhoto {
        LocalPhoto {
            walk_id: walk_id.into(),
            sha256: format!("{walk_id}{n}"),
            captured_local: Some(EVENING.into()),
            status,
        }
    }

    fn tell(rt: &mut Runtime<State>, news: News) {
        rt.update(|s, _| s.apply(news));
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
            s.poll(tx.clock() + 10.0);
        });
        rt.settle_all();
        rt.frame(1.0 / 60.0);
    }

    fn left_edge(rt: &Runtime<State>, key: &str) -> f32 {
        rt.presented(key).unwrap_or_else(|| panic!("no {key}")).0[0]
    }

    #[test]
    fn a_walk_slides_in_from_the_right_and_back_out() {
        let mut rt = runtime();
        let walks = vec![walk("a", 15)];
        tell(
            &mut rt,
            News::Server {
                walks,
                details: vec![],
                local: vec![local("b", 0, Status::Waiting)],
            },
        );
        assert!(rt.find("walk-a").is_some() && rt.find("walk-b").is_some());
        settle(&mut rt);
        tap(&mut rt, "walk-a");
        tell(&mut rt, News::Remembered(detail("a", 4)));
        let start = left_edge(&rt, "add-more");
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        let middle = left_edge(&rt, "add-more");
        settle(&mut rt);
        let end = left_edge(&rt, "add-more");
        assert!(start > middle && middle > end, "{start} → {middle} → {end}");
        assert!((end - 16.0).abs() < 0.5);
        assert_eq!(*rt.state.pages.top(), Page::Walk("a".into()));
        assert!(rt.find("photo-a3").is_some());

        tap(&mut rt, "walk-back");
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            left_edge(&rt, "add-more") > 16.0,
            "it leaves the way it came"
        );
        settle(&mut rt);
        assert!(rt.find("add-more").is_none() && rt.find("walk-a").is_some());
    }

    #[test]
    fn photos_do_not_move_while_they_are_uploaded() {
        let mut rt = runtime();
        rt.update(|s, tx| {
            s.picked.insert("w".into(), 5);
            s.open_walk("w".into(), tx);
        });
        settle(&mut rt);
        let place = |rt: &Runtime<State>, key: &str| rt.presented(key).unwrap().0;
        let empty: Vec<_> = (0..5).map(|n| place(&rt, &format!("picked-{n}"))).collect();
        let places = |rt: &Runtime<State>| -> Vec<_> {
            (0..5).map(|n| place(rt, &format!("photo-w{n}"))).collect()
        };
        let mut photos: Vec<_> = (0..5).map(|n| local("w", n, Status::Waiting)).collect();
        tell(
            &mut rt,
            News::Local {
                photos: photos.clone(),
                added_to: Some("w".into()),
            },
        );
        settle(&mut rt);
        assert_eq!(places(&rt), empty, "photos take the places held for them");
        assert!(rt.find("overlay-w4").is_some());
        for n in 0..5 {
            photos[n].status = Status::Sending;
            tell(
                &mut rt,
                News::Local {
                    photos: photos.clone(),
                    added_to: None,
                },
            );
            assert_eq!(places(&rt), empty);
            photos[n].status = Status::Uploaded;
            tell(
                &mut rt,
                News::Local {
                    photos: photos.clone(),
                    added_to: None,
                },
            );
            assert_eq!(places(&rt), empty);
        }
        let news = News::Server {
            walks: vec![walk("w", 5)],
            details: vec![detail("w", 5)],
            local: vec![],
        };
        tell(&mut rt, news);
        assert_eq!(places(&rt), empty, "nor when the server takes over");
        settle(&mut rt);
        assert!(rt.find("overlay-w4").is_none());
    }

    #[test]
    fn a_notice_goes_away_when_tapped() {
        let mut rt = runtime();
        tell(&mut rt, News::Notice("Skipped 1 photo added before".into()));
        tell(&mut rt, News::Offline(Some("no route".into())));
        settle(&mut rt);
        assert!(rt.find("walks-offline").is_some());
        tap(&mut rt, "walks-notice");
        settle(&mut rt);
        assert!(rt.find("walks-notice").is_none());
    }

    fn read(mut detail: WalkDetail) -> WalkDetail {
        for (n, ticket) in detail.tickets.iter_mut().enumerate() {
            let fact = |kind: &str, text: &str, y| Fact {
                id: String::new(),
                photo_id: String::new(),
                kind: kind.into(),
                text: Some(text.into()),
                hours: None,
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
                kind: None,
            });
            ticket.facts = vec![
                fact("name", &format!("Shop {n}"), 0.2),
                fact("phone", "22 1", 0.8),
            ];
        }
        detail
    }

    #[test]
    fn a_photo_opens_over_its_walk_and_a_fact_zooms_in() {
        let mut rt = runtime();
        let server = |detail| News::Server {
            walks: vec![walk("a", 4)],
            details: vec![detail],
            local: vec![],
        };
        tell(&mut rt, server(detail("a", 4)));
        tap(&mut rt, "walk-a");
        settle(&mut rt);
        let place = rt.presented("photo-a2").unwrap().0;
        assert!(rt.find("chip-a2").is_some(), "it is being read");
        tell(&mut rt, server(read(detail("a", 4))));
        settle(&mut rt);
        assert_eq!(
            rt.presented("photo-a2").unwrap().0,
            place,
            "it stays where it was"
        );
        assert!(rt.find("chip-a2").is_none() && rt.find("caption-a2").is_some());

        tap(&mut rt, "photo-a2");
        settle(&mut rt);
        let page = Page::Photo {
            walk_id: "a".into(),
            ticket_id: "t2".into(),
        };
        assert_eq!(*rt.state.pages.top(), page);
        let height = |rt: &Runtime<State>| rt.presented("viewer-photo").unwrap().0[3];
        let both = height(&rt);
        tap(&mut rt, "item-1");
        settle(&mut rt);
        assert_eq!(rt.state.look, Look::Fact(1));
        assert!(
            height(&rt) > both * 1.5,
            "one fact is seen closer than both"
        );
        let (viewer, frame) = (
            rt.presented("viewer").unwrap().0,
            rt.presented("viewer-frame").unwrap().0,
        );
        assert!(frame[1] >= viewer[1] && frame[1] + frame[3] <= viewer[1] + viewer[3]);
        tap(&mut rt, "item-1");
        settle(&mut rt);
        assert_eq!((rt.state.look, height(&rt)), (Look::Facts, both));

        // Back leads to the walk first, and then home.
        tap(&mut rt, "photo-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Walk("a".into()));
        tap(&mut rt, "walk-back");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Walks);
    }

    #[test]
    fn a_failed_reading_can_be_tried_again() {
        let mut rt = runtime();
        let mut failed = detail("a", 1);
        failed.tickets[0].reading = ReadingState::Failed;
        failed.tickets[0].stuck = true;
        failed.tickets[0].problem = Some("The AI service did not answer.".into());
        tell(
            &mut rt,
            News::Server {
                walks: vec![walk("a", 1)],
                details: vec![failed],
                local: vec![],
            },
        );
        tap(&mut rt, "walk-a");
        settle(&mut rt);
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        tap(&mut rt, "retry");
        let sent: Vec<_> = rt.state.start.as_ref().unwrap().0.try_iter().collect();
        assert!(matches!(&sent[..], [.., Command::Retry(id)] if id == "t0"));
        assert!(
            sent.iter()
                .any(|c| matches!(c, Command::Enlarge { photo_id, .. } if photo_id == "id-0"))
        );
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
            fact_id: None,
            optional: false,
            issues: vec![],
        }
    }

    /// A walk with a new phone number to decide, a place to choose, and a photo that is correct.
    fn checkable() -> WalkDetail {
        let mut detail = read(detail("a", 3));
        detail.tickets[0].changes = vec![
            change("phone", "+48 1", Decision::Pending),
            change("website", "https://a.pl", Decision::Accepted),
        ];
        let place = |id: i64| Place {
            object: format!("node/{id}").parse().unwrap(),
            location: Location {
                lat: 52.0,
                lon: 21.0,
            },
            tags: Tags::from([
                ("name".into(), format!("Place {id}")),
                ("shop".into(), "tea".into()),
            ]),
            distance_m: 5.0,
            chance: Some(0.4),
        };
        detail.tickets[1].state = TicketState::NeedsChoice;
        detail.tickets[1].place = None;
        detail.tickets[1].suggestion = Some(Suggestion {
            answer: Some(PlaceAnswer::Same),
            kind: Some("shop=massage".into()),
            places: vec![place(1), place(2)],
        });
        detail
    }

    fn server(detail: WalkDetail) -> News {
        News::Server {
            walks: vec![detail.walk.clone()],
            details: vec![detail],
            local: vec![],
        }
    }

    /// What was sent to the worker since the last time.
    fn sent(rt: &Runtime<State>) -> Vec<Act> {
        let commands = rt.state.start.as_ref().unwrap().0.try_iter();
        let act = |command| match command {
            Command::Act { act, .. } => Some(act),
            _ => None,
        };
        commands.filter_map(act).collect()
    }

    fn open_checkable() -> Runtime<State> {
        let mut rt = runtime();
        tell(&mut rt, server(checkable()));
        tap(&mut rt, "walk-a");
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
    fn a_ready_walk_is_sorted_by_result_and_checked_one_by_one() {
        let mut rt = open_checkable();
        let top = |rt: &Runtime<State>, n: u32| rt.presented(&format!("ticket-t{n}")).unwrap().0[1];
        assert!(top(&rt, 1) < top(&rt, 0) && top(&rt, 0) < top(&rt, 2));

        tap(&mut rt, "check");
        settle(&mut rt);
        let on = |rt: &Runtime<State>| match rt.state.pages.top() {
            Page::Photo { ticket_id, .. } => ticket_id.clone(),
            page => panic!("{page:?}"),
        };
        assert_eq!(on(&rt), "t1");
        tap(&mut rt, "skip");
        assert_eq!(on(&rt), "t0");
        settle(&mut rt);
        assert_eq!(
            rt.state.pages.depth(),
            3,
            "the skipped photo is not behind this one"
        );

        // Nothing happens while something is undecided.
        tap(&mut rt, "done");
        assert_eq!(on(&rt), "t0");
        let items = crate::review::items(rt.state.any_ticket("t0").unwrap());
        let phone = items.iter().position(|item| item.pending()).unwrap();
        reach(&mut rt, &format!("accept-{phone}"));
        assert_eq!(rt.state.any_ticket("t0").unwrap().pending(), 0);
        tap(&mut rt, "done");
        settle(&mut rt);
        assert_eq!(on(&rt), "t2");
        tap(&mut rt, "done");
        settle(&mut rt);
        assert_eq!(
            *rt.state.pages.top(),
            Page::Walk("a".into()),
            "after the last one"
        );
        assert!(rt.find("check").is_none());
        let sent = sent(&rt);
        assert!(
            matches!(&sent[..], [Act::Skip, Act::Decide(decide), Act::Done, Act::Done] if decide.key == "phone"),
            "{sent:?}"
        );
    }

    #[test]
    fn decisions_survive_an_older_answer_of_the_server() {
        let mut rt = open_checkable();
        rt.update(|s, _| s.decide("t0", &["phone".into()], Decision::Rejected, None));
        tell(&mut rt, server(checkable()));
        assert_eq!(rt.state.any_ticket("t0").unwrap().pending(), 0);
        // The server's answer to the decision itself is the truth.
        let mut saved = checkable().tickets.remove(0);
        saved.revision = 9;
        tell(&mut rt, News::Saved(saved));
        let ticket = rt.state.any_ticket("t0").unwrap();
        assert_eq!((ticket.revision, ticket.pending()), (9, 1));
        // And a refused one is replaced by the next answer.
        rt.update(|s, _| s.decide("t0", &["phone".into()], Decision::Rejected, None));
        tell(&mut rt, News::NotSaved("t0".into()));
        tell(&mut rt, server(checkable()));
        assert_eq!(rt.state.any_ticket("t0").unwrap().pending(), 1);
    }

    #[test]
    fn a_value_can_be_written() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t0");
        settle(&mut rt);
        let items = crate::review::items(rt.state.any_ticket("t0").unwrap());
        let phone = items.iter().position(|item| item.pending()).unwrap();
        reach(&mut rt, &format!("edit-{phone}"));
        assert_eq!(rt.state.edit.text, "+48 1");
        rt.update(|s, _| s.edit = TextEdit::new("+48 2"));
        reach(&mut rt, "save-edit");
        let changes = &rt.state.any_ticket("t0").unwrap().changes;
        assert_eq!(
            (changes[0].value.as_deref(), changes[0].decision),
            (Some("+48 2"), Decision::Accepted)
        );
        assert!(rt.state.editing.is_none());
        assert!(matches!(&sent(&rt)[..], [Act::Decide(d)] if d.value.as_deref() == Some("+48 2")));
    }

    #[test]
    fn the_place_is_chosen_and_then_reviewed() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        reach(&mut rt, "place-node/2");
        reach(&mut rt, "answer-renamed");
        tap(&mut rt, "continue");
        tap(&mut rt, "continue");
        let sent = sent(&rt);
        let [Act::Place(place)] = &sent[..] else {
            panic!("{sent:?}")
        };
        assert_eq!(
            (place.answer, place.object.unwrap().id, &place.kind),
            (PlaceAnswer::Renamed, 2, &None)
        );
        let mut saved = checkable().tickets.remove(0);
        saved.id = "t1".into();
        tell(&mut rt, News::Saved(saved));
        settle(&mut rt);
        assert!(rt.find("done").is_some() && rt.find("continue").is_none());

        // The mapper can still change their mind.
        reach(&mut rt, "other-place");
        assert!(rt.find("continue").is_some());
        tap(&mut rt, "keep-place");
        settle(&mut rt);
        assert!(rt.find("done").is_some());
    }

    #[test]
    fn a_new_place_is_put_on_the_map() {
        let mut rt = open_checkable();
        tap(&mut rt, "ticket-t1");
        settle(&mut rt);
        reach(&mut rt, "answer-new");
        reach(&mut rt, "kind");
        rt.update(|s, _| s.filter = TextEdit::new("bubble"));
        reach(&mut rt, "kind-amenity=cafe");
        tap(&mut rt, "continue");
        settle(&mut rt);
        assert!(matches!(
            rt.state.pages.top(),
            Page::Map {
                what: Point::NewPlace,
                ..
            }
        ));
        assert!(rt.state.map_size.1 > 300.0, "{:?}", rt.state.map_size);
        let start = rt.state.map.centre;
        let (x, y) = rt.find("map").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_move(x + 50.0, y);
        rt.pointer_up(x + 50.0, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.map.centre.lon < start.lon);
        tap(&mut rt, "use-position");
        settle(&mut rt);
        assert!(matches!(rt.state.pages.top(), Page::Photo { .. }));
        let sent = sent(&rt);
        let [Act::Place(place)] = &sent[..] else {
            panic!("{sent:?}")
        };
        assert_eq!((place.answer, place.object), (PlaceAnswer::New, None));
        assert_eq!(place.kind.as_deref(), Some("amenity=cafe"));
        assert!(place.location.unwrap().lon < start.lon);
    }

    #[test]
    fn a_checked_walk_is_sent_after_a_last_look() {
        let mut rt = runtime();
        let mut walk = checkable();
        for ticket in &mut walk.tickets {
            ticket.state = TicketState::Ready;
        }
        tell(&mut rt, server(walk.clone()));
        tap(&mut rt, "walk-a");
        settle(&mut rt);
        tap(&mut rt, "send");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Send("a".into()));
        tap(&mut rt, "confirm-send");
        assert!(rt.find("confirm-send").is_none(), "one tap is enough");
        let commands: Vec<_> = rt.state.start.as_ref().unwrap().0.try_iter().collect();
        assert!(matches!(
            commands.last(),
            Some(Command::Send { walk_id, comment }) if walk_id == "a" && comment == "Survey"
        ));
        tell(&mut rt, News::Sent(Err("no answer".into())));
        settle(&mut rt);
        tap(&mut rt, "confirm-send");
        let sent = Sent {
            sent: 2,
            check_again: 1,
            changeset_url: Some("https://example.org/changeset/1".into()),
        };
        tell(&mut rt, News::Sent(Ok(sent)));
        settle(&mut rt);
        assert!(rt.find("open-changeset").is_some());
        tap(&mut rt, "back-to-walk");
        settle(&mut rt);
        assert_eq!(*rt.state.pages.top(), Page::Walk("a".into()));

        // Without an account, there is nothing to press.
        walk.can_send = false;
        tell(&mut rt, server(walk));
        tap(&mut rt, "send");
        settle(&mut rt);
        assert!(rt.find("confirm-send").is_none());
    }
}
