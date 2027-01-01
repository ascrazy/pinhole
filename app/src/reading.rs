//! Gets everything ready for the mapper that takes time: it reads photos and finds their places with an AI,
//! and gets what is around them from the map. All of it happens on threads of its own.
//!
//! What is left to do is in the database, so after a restart it goes on where it was, and what was paid for
//! already does not cost anything. See docs/reading.md.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use crate::diagnostics::{Attempt, Event, Outcome, Stage};
use pinhole_ai::{
    find::sign,
    photo::{self, ImageError, ModelImage},
};
use pinhole_core::data::TicketState;
use pinhole_core::{
    places::{Near, Point, REACH, overpass::Area},
    record::{Record, Work},
};
use pinhole_protocol::AiOffer;
use pinhole_protocol::{Activated, Models};

use crate::{
    ai::{Ai, Choice},
    answers::Answers,
    atlas::{self, Atlas},
    background::Transfer,
    chatgpt::ChatGpt,
    connection::{Connection, Service},
    example,
    local::{self, Local, now_ms},
    outbox::new_id,
    photos::{Photos, one_at_a_time},
    provider::{Asking, OwnPlan, Pinhole, Provider, Trouble, Why},
    server::Server,
    worker::{Home, Nudge},
};

/// Photos that are read at once.
const READS: usize = 3;
/// One after the other, so that the first one of a walk gets the map for all others.
const FINDS: usize = 1;
/// How long to wait after each failure of a task. After the last one, it is given up.
const PAUSES: [u64; 6] = [30, 2 * 60, 10 * 60, 30 * 60, 2 * 60 * 60, 6 * 60 * 60];
/// How long to wait while the provider has no money.
const UNPAID: Duration = Duration::from_secs(5 * 60);
/// While a service is down, other tasks would only fail as well.
const DOWN: Duration = Duration::from_secs(60);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// Overpass did not answer, which is not about an AI. See `app/core/src/words.rs`.
const NO_MAP: &str = "osm_unavailable";
/// How often to look whether nobody needs this any more, while waiting.
const STEP: Duration = Duration::from_millis(250);
/// How often to ask whether there is more budget, while the app is on the screen.
const BUDGET: Duration = Duration::from_secs(15);
/// How long what is around a walk is new enough to look for places in it.
const FRESH: Duration = Duration::from_secs(12 * 60 * 60);
/// For so many photos that are to be checked, the map around them is kept ready.
const READY: usize = 60;

enum Order {
    /// There is probably something new to do.
    Look,
    /// The mapper wants it now, whatever went wrong before.
    Insist,
    /// The mapper looks at the map around this ticket.
    Around(String),
    Ended(Key, Ended),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Ticket(String),
    /// The map around a walk.
    Walk(String),
}

/// How something came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    Done,
    /// Leave the provider alone for this long.
    Rest(Duration),
    /// The map could not be read.
    NoMap,
}

/// What the worker wants to know.
#[derive(Default)]
struct Shared {
    /// Nobody needs the results any more.
    is_over: AtomicBool,
    is_visible: AtomicBool,
    /// The tickets that are worked on.
    doing: Mutex<HashSet<String>>,
    /// The Pinhole AI for this mapper. None if that is not known.
    offer: Mutex<Option<AiOffer>>,
    /// Walks around which the map is known better than before.
    mapped: Mutex<Vec<String>>,
    /// Why the AI has not worked for longer than a moment, by the code of the reason.
    failing: Mutex<Option<String>>,
    /// Our server was asked something, so less of the budget can be left.
    has_spent: AtomicBool,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Reading {
    orders: Sender<Order>,
    shared: Arc<Shared>,
}

/// Everything that the threads need.
#[derive(Clone)]
struct Desk {
    local: Arc<Local>,
    atlas: Arc<Atlas>,
    /// None without an account.
    server: Option<Arc<Server>>,
    connection: Arc<Connection>,
    chatgpt: Arc<ChatGpt>,
    answers: Answers,
    /// Where the mapper's choice of an AI is.
    files: PathBuf,
    photos: Photos,
    transfer: Arc<Transfer>,
    nudge: Nudge,
    /// Overpass belongs to volunteers, so it gets one request after the other.
    turn: Arc<Mutex<()>>,
    shared: Arc<Shared>,
}

impl Reading {
    /// The threads end soon after this is dropped.
    pub fn start(
        home: &Home,
        session: Option<&Activated>,
        local: &Arc<Local>,
        photos: &Photos,
        nudge: &Nudge,
    ) -> Self {
        let (orders, inbox) = channel();
        let shared = Arc::<Shared>::default();
        shared.is_visible.store(true, Ordering::Relaxed);
        let server =
            session.map(|session| Server::for_reading(&home.address, Some(&session.token)));
        let desk = Desk {
            local: Arc::clone(local),
            atlas: Arc::clone(&home.atlas),
            server: server.map(Arc::new),
            connection: Arc::clone(&home.connection),
            chatgpt: Arc::clone(&home.chatgpt),
            answers: Answers::new(&home.files),
            files: home.files.clone(),
            photos: photos.clone(),
            transfer: Arc::clone(&home.transfer),
            nudge: Arc::clone(nudge),
            turn: Arc::default(),
            shared: Arc::clone(&shared),
        };
        let results = orders.clone();
        thread::spawn(move || desk.run(&inbox, &results));
        Self { orders, shared }
    }

    fn order(&self, order: Order) {
        #[expect(clippy::let_underscore_must_use, reason = "the app is closing")]
        let _ = self.orders.send(order);
    }

    pub fn look(&self) {
        self.order(Order::Look);
    }

    pub fn insist(&self) {
        self.order(Order::Insist);
    }

    /// Gets the map around a ticket if it is not known.
    pub fn look_around(&self, ticket_id: String) {
        self.order(Order::Around(ticket_id));
    }

    pub fn set_visible(&self, visible: bool) {
        self.shared.is_visible.store(visible, Ordering::Relaxed);
        if visible {
            self.look();
        }
    }

    pub fn is_doing(&self, ticket_id: &str) -> bool {
        lock(&self.shared.doing).contains(ticket_id)
    }

    /// The walks around which the map is known better than the last time this was asked.
    pub fn mapped(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.shared.mapped))
    }

    /// Whether less of Pinhole AI can be left than before. Says so once.
    pub fn has_spent(&self) -> bool {
        self.shared.has_spent.swap(false, Ordering::Relaxed)
    }

    /// Why the AI in use has not worked for longer than a moment.
    pub fn failing(&self) -> Option<String> {
        lock(&self.shared.failing).clone()
    }

    /// None if our server has not said it yet.
    pub fn offer(&self) -> Option<AiOffer> {
        lock(&self.shared.offer).clone()
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.shared.is_over.store(true, Ordering::Relaxed);
        // Wakes it up.
        self.look();
    }
}

fn soonest(times: impl IntoIterator<Item = Option<Instant>>) -> Option<Instant> {
    times.into_iter().flatten().min()
}

impl From<local::Trouble> for Trouble {
    fn from(trouble: local::Trouble) -> Self {
        match trouble {
            // The task is as it was, and what was answered is still there.
            local::Trouble::Failed(error) => Self::Unsaved(error.to_string()),
            local::Trouble::Gone | local::Trouble::Refused(_) => Self::Over,
        }
    }
}

/// Something that can be done now.
struct Due {
    ticket_id: String,
    work: Work,
}

impl Desk {
    fn is_over(&self) -> bool {
        self.shared.is_over.load(Ordering::Relaxed)
    }

    fn works(&self, service: Service) {
        if self.connection.works(service) {
            (self.nudge)();
        }
    }

    /// Whether the AI works, and if not, why.
    fn fails(&self, code: Option<&str>) {
        let old = std::mem::replace(&mut *lock(&self.shared.failing), code.map(str::to_owned));
        if old.as_deref() != code {
            (self.nudge)();
        }
    }

    /// Whether this phone can read the photo of a ticket.
    fn can_read(&self, record: &Record) -> bool {
        let photo = record.photos.first();
        photo.is_some_and(|photo| self.photos.is_sharp(&photo.sha256))
    }

    /// Hands out tasks to other threads until nobody needs it any more.
    fn run(&self, inbox: &Receiver<Order>, results: &Sender<Order>) {
        let mut doing = HashMap::<Key, Option<Work>>::new();
        // When the map around a walk is tried again, and how often it failed.
        let mut unmapped = HashMap::<String, (Instant, u32)>::new();
        let mut wanted = Vec::<String>::new();
        let mut look_at = Some(Instant::now());
        let mut rest = None::<Instant>;
        let mut asked_offer = None::<Instant>;
        let mut pause = FIRST_PAUSE;
        self.answers.tidy();
        loop {
            let order = match look_at {
                Some(at) => {
                    match inbox.recv_timeout(at.saturating_duration_since(Instant::now())) {
                        Ok(order) => Some(order),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                None => match inbox.recv() {
                    Ok(order) => Some(order),
                    Err(_) => return,
                },
            };
            if self.is_over() {
                return;
            }
            let now = Instant::now();
            if let Some(order) = order {
                match order {
                    Order::Ended(key, ended) => {
                        doing.remove(&key);
                        self.show(&doing);
                        match (key, ended) {
                            (_, Ended::Rest(time)) => {
                                rest = Some(rest.unwrap_or(now).max(now + time));
                            }
                            (Key::Walk(id), Ended::NoMap) => {
                                let failures = unmapped.get(&id).map_or(0, |(_, n)| *n);
                                let pause = PAUSES[(failures as usize).min(PAUSES.len() - 1)];
                                let until = now + Duration::from_secs(pause);
                                unmapped.insert(id, (until, failures + 1));
                            }
                            (Key::Walk(id), Ended::Done) => {
                                unmapped.remove(&id);
                            }
                            _ => {}
                        }
                    }
                    Order::Insist => {
                        // It can be another AI now.
                        self.fails(None);
                        rest = None;
                        asked_offer = None;
                        pause = FIRST_PAUSE;
                        unmapped.clear();
                    }
                    Order::Around(ticket_id) => {
                        if let Some(record) = self.local.record(&ticket_id) {
                            unmapped.remove(&record.walk_id);
                            wanted.push(ticket_id);
                        }
                    }
                    Order::Look => {}
                }
                // There can be more of these, and one look is enough for all.
                look_at = Some(now);
                continue;
            }
            rest = rest.filter(|until| *until > now);
            // Nothing of what follows matters to it: no AI, no connection, and no pause.
            self.go_on_with_example(&mut doing, results);
            let plan = self.chatgpt.plan();
            let choice = Choice::load(&self.files);
            let used = choice.used(self.server.is_some(), plan.is_some());
            let mut next = Vec::new();
            // Our AI says which models it has, and whether there is a budget.
            if let (Some(Ai::Pinhole), Some(server)) = (used, &self.server) {
                let is_used_up = |offer: &AiOffer| offer.photos_left == 0;
                let known = lock(&self.shared.offer).clone();
                let is_visible = self.shared.is_visible.load(Ordering::Relaxed);
                let is_old = asked_offer.is_none_or(|at| at.elapsed() >= BUDGET);
                if known.is_none()
                    || asked_offer.is_none()
                    || known.is_some_and(|it| is_used_up(&it)) && is_old && is_visible
                {
                    let start = Instant::now();
                    match server.offer(self.searches()) {
                        Ok(offer) => {
                            self.works(Service::Pinhole);
                            asked_offer = Some(Instant::now());
                            pause = FIRST_PAUSE;
                            let old = lock(&self.shared.offer).replace(offer.clone());
                            if old.as_ref() != Some(&offer) {
                                (self.nudge)();
                            }
                        }
                        // The allowance notices as well.
                        Err(refusal) if matches!(refusal.status, 401 | 426) => {}
                        Err(refusal) => {
                            self.connection
                                .fails(Service::Pinhole, start, &refusal.detail);
                            self.transfer.failed();
                            next.push(Some(Instant::now() + pause));
                            pause = (pause * 2).min(LONGEST_PAUSE);
                        }
                    }
                }
                if is_visible && lock(&self.shared.offer).as_ref().is_some_and(is_used_up) {
                    next.push(Some(Instant::now() + BUDGET));
                }
            }
            let offer = lock(&self.shared.offer).clone();
            let models = offer.as_ref().and_then(|offer| offer.models.clone());
            // A server without an AI is the same as none at all.
            let used = used.filter(|ai| *ai != Ai::Pinhole || offer.is_none() || models.is_some());
            let stop = plan
                .filter(|_| used == Some(Ai::ChatGpt))
                .and_then(|plan| plan.stop);
            // After a pause, one question is enough to find out whether the plan works again.
            let is_trial = stop.is_some_and(|stop| stop.lasts() == Some(Duration::ZERO));
            let is_stopped = stop.is_some() && !is_trial;
            let is_used_up = used == Some(Ai::Pinhole)
                && offer.as_ref().is_some_and(|offer| offer.photos_left == 0);
            let can_ask = match used {
                None => false,
                Some(Ai::Pinhole) => models.is_some(),
                Some(Ai::ChatGpt) => !is_stopped,
            };
            let count = |doing: &HashMap<Key, Option<Work>>, work| {
                doing.values().filter(|it| **it == Some(work)).count()
            };
            // Of the last ones, those that come first in the line get them, and not whichever is faster.
            let reads = match &offer {
                Some(offer) if used == Some(Ai::Pinhole) => READS.min(offer.photos_left as usize),
                _ => READS,
            };
            let mut due = self.due();
            due.retain(|due| !doing.contains_key(&Key::Ticket(due.ticket_id.clone())));
            for Due { ticket_id, work } in due {
                let is_free = match work {
                    // Without an AI, the mapper chooses from the closest places.
                    Work::Find => (used.is_none() || can_ask) && count(&doing, Work::Find) < FINDS,
                    Work::Read => can_ask && !is_used_up && count(&doing, Work::Read) < reads,
                };
                if !is_free || rest.is_some() || is_trial && !doing.is_empty() {
                    continue;
                }
                let key = Key::Ticket(ticket_id.clone());
                doing.insert(key.clone(), Some(work));
                let (desk, models, results) = (self.clone(), models.clone(), results.clone());
                thread::spawn(move || {
                    let ended = desk.work_on(&ticket_id, work, used, models.unwrap_or_default());
                    #[expect(clippy::let_underscore_must_use, reason = "nobody needs it any more")]
                    let _ = results.send(Order::Ended(key, ended));
                });
            }
            // What the mapper looks at comes first.
            let is_mapping = doing.keys().any(|key| matches!(key, Key::Walk(_)));
            if !is_mapping {
                let is_due = |id: &String| unmapped.get(id).is_none_or(|(until, _)| *until <= now);
                let first = std::mem::take(&mut wanted)
                    .into_iter()
                    .filter_map(|id| self.local.record(&id));
                let mut open = first.chain(self.to_check());
                let missing =
                    open.find(|record| is_due(&record.walk_id) && !self.is_mapped(record));
                if let Some(record) = missing {
                    let key = Key::Walk(record.walk_id.clone());
                    doing.insert(key.clone(), None);
                    let (desk, results) = (self.clone(), results.clone());
                    thread::spawn(move || {
                        let ended = match desk.surroundings(&record, None) {
                            Ok(_) => Ended::Done,
                            Err(_) => Ended::NoMap,
                        };
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "nobody needs it any more"
                        )]
                        let _ = results.send(Order::Ended(key, ended));
                    });
                }
            }
            self.show(&doing);
            // Nothing goes on until there is an AI again, so Android need not keep the app running.
            let left = self.left(can_ask && !is_used_up, used.is_none() || can_ask);
            self.transfer.reads(left);
            let is_idle = doing.keys().all(|key| matches!(key, Key::Walk(_)));
            if is_idle && left > 0 {
                // Everything waits, so Android need not keep the app running for long.
                self.transfer.failed();
            }
            let plan_again = stop.filter(|_| is_stopped).and_then(|stop| stop.lasts());
            next.push(plan_again.map(|time| now + time + STEP));
            next.push(rest);
            next.push(self.next_try());
            next.push(
                unmapped
                    .values()
                    .map(|(until, _)| *until)
                    .filter(|until| *until > now)
                    .min(),
            );
            look_at = soonest(next);
        }
    }

    /// Reads the example, and then finds its place.
    fn go_on_with_example(&self, doing: &mut HashMap<Key, Option<Work>>, results: &Sender<Order>) {
        let now = now_ms();
        let due = self.local.each(|record| {
            let work = record.due(now).filter(|_| record.is_example())?.work;
            Some((record.id.clone(), work))
        });
        for (id, work) in due {
            let key = Key::Ticket(id.clone());
            if doing.contains_key(&key) {
                continue;
            }
            doing.insert(key.clone(), Some(work));
            let (desk, results) = (self.clone(), results.clone());
            thread::spawn(move || {
                desk.work_on_example(&id, work);
                #[expect(clippy::let_underscore_must_use, reason = "nobody needs it any more")]
                let _ = results.send(Order::Ended(key, Ended::Done));
            });
        }
    }

    /// Takes as long as it needs to be seen. All answers are a part of the app, so nobody is asked.
    fn work_on_example(&self, id: &str, work: Work) {
        let known = &*example::KNOWN;
        let mut pause = example::time_for(work);
        while self.wait(pause) {
            let done = self.local.change(id, |record| {
                match work {
                    Work::Read => {
                        record.read(example::MODEL, known.facts.clone(), new_id, now_ms());
                    }
                    Work::Find => record.found(Some(&known.found), false, &known.area, now_ms()),
                }
                Ok(())
            });
            // This phone may be able to save it later.
            if !matches!(done, Err(local::Trouble::Failed(_))) {
                return;
            }
            pause = DOWN;
        }
    }

    /// False if nobody needs anything any more.
    fn wait(&self, time: Duration) -> bool {
        let until = Instant::now() + time;
        while Instant::now() < until {
            if self.is_over() {
                return false;
            }
            thread::sleep(STEP);
        }
        !self.is_over()
    }

    fn show(&self, doing: &HashMap<Key, Option<Work>>) {
        let tickets = doing.keys().filter_map(|key| match key {
            Key::Ticket(id) => Some(id.clone()),
            Key::Walk(_) => None,
        });
        let tickets: HashSet<_> = tickets.collect();
        let mut shown = lock(&self.shared.doing);
        if *shown != tickets {
            *shown = tickets;
            drop(shown);
            (self.nudge)();
        }
    }

    /// Photos that were read and still need their place.
    fn searches(&self) -> usize {
        let needs = |record: &Record| {
            let task = record.task.as_ref().filter(|_| record.is_waiting())?;
            (task.work == Work::Find && !record.is_example()).then_some(())
        };
        self.local.each(needs).len()
    }

    /// Everything that can be done now, first what gives the mapper something to do. What they asked for comes
    /// before the rest, which is in the order of the inbox.
    fn due(&self) -> Vec<Due> {
        let now = now_ms();
        let mut all = self.local.each(|record| {
            let work = record.due(now).filter(|_| !record.is_example())?.work;
            if work == Work::Read && !self.can_read(record) {
                return None;
            }
            let asked_at = record.task.as_ref().map_or(0, |task| task.asked_at);
            let photo = record.photos.first();
            // As in `review::sort_newest_first`.
            let time = photo.and_then(|photo| photo.captured_local.clone());
            let sha256 = photo.map(|photo| photo.sha256.clone());
            let place = (time.is_none(), Reverse(time), sha256, record.id.clone());
            let due = Due {
                ticket_id: record.id.clone(),
                work,
            };
            Some(((work == Work::Read, asked_at == 0, asked_at, place), due))
        });
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all.into_iter().map(|(_, due)| due).collect()
    }

    /// How many photos the app still has to do something with, if it can.
    fn left(&self, reads: bool, finds: bool) -> usize {
        let counts = |record: &Record| {
            // The example goes on whenever the app is open.
            let is_ours = record.is_waiting() && !record.is_example();
            let task = record.task.as_ref().filter(|_| is_ours)?;
            let can_be_done = match task.work {
                Work::Read => reads && self.can_read(record),
                Work::Find => finds,
            };
            can_be_done.then_some(())
        };
        self.local.each(counts).len()
    }

    /// When a task can be tried again that failed.
    fn next_try(&self) -> Option<Instant> {
        let now = now_ms();
        let later = |record: &Record| {
            let task = record.task.as_ref().filter(|_| record.is_waiting())?;
            (task.again_at > now).then_some(task.again_at)
        };
        let next = self.local.each(later).into_iter().min()?;
        let wait = Duration::from_millis(u64::try_from(next - now).ok()?);
        Some(Instant::now() + wait + STEP)
    }

    /// The photos that the mapper checks next, newest first.
    fn to_check(&self) -> impl Iterator<Item = Record> {
        let is_open = |record: &Record| match record.state {
            TicketState::NeedsChoice | TicketState::NeedsReview => true,
            // An AI gets the map when it looks for the place. Without one, the mapper does.
            TicketState::Working => record.is_unread(),
            _ => false,
        };
        let mut open = self
            .local
            .each(|record| is_open(record).then(|| record.clone()));
        open.sort_by(|a, b| b.id.cmp(&a.id));
        open.truncate(READY);
        open.into_iter()
    }

    /// Whether everything around a photo is known, however old that is.
    fn is_mapped(&self, record: &Record) -> bool {
        let Some(point) = record.location else {
            return true;
        };
        let known = self.local.area(&record.walk_id).ok().flatten();
        known.is_some_and(|(_, area)| area.covers(point, REACH))
    }

    /// What is around a walk, with this photo. It is read once for all photos of the walk, and only around those
    /// that are new. Without `fresh`, it can be old.
    fn surroundings(&self, record: &Record, fresh: Option<Duration>) -> Result<Area, Trouble> {
        let point = record.location.ok_or(Trouble::Over)?;
        let _turn = lock(&self.turn);
        let now = now_ms();
        let age = fresh.map_or(i64::MAX, |age| {
            i64::try_from(age.as_millis()).unwrap_or(i64::MAX)
        });
        let since = now.saturating_sub(age);
        if record.is_example() {
            let area = example::KNOWN.area.clone();
            let added = self.local.add_area(&record.walk_id, area.clone(), now, now);
            added.map_err(local::Trouble::from)?;
            lock(&self.shared.mapped).push(record.walk_id.clone());
            (self.nudge)();
            return Ok(area);
        }
        let known = self
            .local
            .area(&record.walk_id)
            .map_err(local::Trouble::from)?;
        let known = known
            .filter(|(read_at, _)| *read_at >= since)
            .map(|(_, area)| area);
        let is_known = |point: &Point| {
            known
                .as_ref()
                .is_some_and(|area| area.covers(*point, REACH))
        };
        if let Some(area) = known.as_ref().filter(|_| is_known(&point)) {
            return Ok(area.clone());
        }
        let mut points: Vec<Point> = self.local.each(|other| {
            let is_ours = other.walk_id == record.walk_id;
            other.location.filter(|point| is_ours && !is_known(point))
        });
        points.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        points.dedup();
        let start = Instant::now();
        let area = self
            .atlas
            .around(&points)
            .map_err(|trouble| match trouble {
                atlas::Trouble::NoConnection(why) => {
                    self.connection.fails(Service::Atlas, start, &why);
                    (self.nudge)();
                    Trouble::Offline(why)
                }
                atlas::Trouble::Refused(status, wait, why) => {
                    self.works(Service::Atlas);
                    Trouble::Later(Why {
                        at_least: wait,
                        ..Why::new(NO_MAP, format!("{status}: {why}"))
                    })
                }
            })?;
        self.works(Service::Atlas);
        // Another photo can be sent while the map is read, which counts then.
        let added = self.local.add_area(&record.walk_id, area, since, now);
        added.map_err(local::Trouble::from)?;
        lock(&self.shared.mapped).push(record.walk_id.clone());
        (self.nudge)();
        let known = self
            .local
            .area(&record.walk_id)
            .map_err(local::Trouble::from)?;
        known.map(|(_, area)| area).ok_or(Trouble::Over)
    }

    /// Does a task, or writes down why not. Without a connection, it tries again until there is one.
    fn work_on(&self, id: &str, work: Work, used: Option<Ai>, models: Models) -> Ended {
        let started = self.local.change(id, |record| Ok(record.start()));
        let record = match started {
            Ok((record, true)) => record,
            Ok((_, false)) | Err(local::Trouble::Gone | local::Trouble::Refused(_)) => {
                return Ended::Done;
            }
            Err(local::Trouble::Failed(_)) => return Ended::Rest(DOWN),
        };
        let Some(task) = record.task.clone().filter(|task| task.work == work) else {
            return Ended::Done;
        };
        let asking = Asking {
            is_again: task.starts > 1 || task.failures > 0,
            waiting: self
                .searches()
                .saturating_sub(usize::from(work == Work::Find)),
            id: task.question.clone(),
        };
        let pinhole = self.server.as_ref().map(|server| Pinhole {
            server,
            models: &models,
        });
        let own = OwnPlan {
            chatgpt: &self.chatgpt,
            local: &self.local,
            answers: &self.answers,
            pinhole,
        };
        // An answer that is saved here counts, also if the plan was disconnected in the meantime.
        let is_own = used == Some(Ai::ChatGpt) || self.answers.is_there(&asking.id);
        let provider: Option<&dyn Provider> = match &pinhole {
            _ if is_own => Some(&own),
            Some(pinhole) if used == Some(Ai::Pinhole) => Some(pinhole),
            _ => None,
        };
        let attempt = Attempt::begin(match work {
            Work::Read => Stage::Read,
            Work::Find => Stage::Find,
        });
        let done = match (work, provider) {
            (Work::Read, None) => Err(Trouble::Waits),
            (Work::Read, Some(provider)) => self.read(&record, &asking, provider),
            (Work::Find, provider) => self.find(&record, &asking, provider),
        };
        attempt.end(match &done {
            Ok(()) => Outcome::Ok,
            Err(Trouble::Offline(_)) => Outcome::Offline,
            Err(Trouble::Busy) => Outcome::Busy,
            Err(Trouble::Over) => Outcome::Cancelled,
            Err(Trouble::UsedUp) => Outcome::NoBudget,
            Err(Trouble::Waits) => Outcome::Waiting,
            Err(Trouble::Unsaved(_)) => Outcome::Storage,
            Err(Trouble::Unpaid(_)) => Outcome::Unpaid,
            Err(Trouble::Later(_)) => Outcome::Retry,
            Err(Trouble::Once(_)) => Outcome::InvalidAnswer,
            Err(Trouble::Never(_)) => Outcome::Rejected,
        });
        let mut rest = None;
        let mut write = |why: Why, next: Option<Duration>, counts: bool, is_useless: bool| {
            let again_at =
                next.map(|pause| now_ms() + i64::try_from(pause.as_millis()).unwrap_or(0));
            let question = is_useless.then(new_id);
            let failed = |record: &mut Record| {
                record.failed(&why.code, again_at, counts, question);
                Ok(())
            };
            // If even that cannot be saved, it is tried again like any other task.
            if self.local.change(id, failed).is_err() {
                rest = Some(DOWN);
            }
        };
        if !is_own && pinhole.is_some() && !matches!(done, Err(Trouble::Offline(_))) {
            self.shared.has_spent.store(true, Ordering::Relaxed);
            (self.nudge)();
        }
        let mut is_over = false;
        match done {
            Ok(()) => {
                is_over = true;
                if used.is_some() {
                    self.fails(None);
                }
                self.transfer.worked();
            }
            Err(Trouble::Over) => is_over = true,
            // The next look finds that there is no budget, or no plan.
            Err(Trouble::UsedUp) => {
                if let Some(offer) = lock(&self.shared.offer).as_mut() {
                    offer.photos_left = 0;
                }
                self.interrupted(id);
            }
            Err(Trouble::Waits | Trouble::Offline(_) | Trouble::Busy) => self.interrupted(id),
            // This phone cannot save.
            Err(Trouble::Unsaved(_)) => rest = Some(DOWN),
            Err(Trouble::Unpaid(why)) => {
                self.fails(Some(&why.code));
                let pause = UNPAID.max(why.at_least.unwrap_or_default());
                write(why, Some(pause), false, false);
                rest = Some(pause);
            }
            Err(Trouble::Later(why)) => {
                // Once can be bad luck. Without the map, nobody could choose a place by hand either.
                if task.failures > 0 && why.code != NO_MAP {
                    self.fails(Some(&why.code));
                }
                let next = pause_after(task.failures);
                let next = next.map(|pause| pause.max(why.at_least.unwrap_or_default()));
                write(why, next, true, false);
                rest = rest.or(Some(next.unwrap_or(DOWN).min(DOWN)));
            }
            Err(Trouble::Once(why)) => {
                is_over = true;
                let next = pause_after(task.failures).filter(|_| task.failures == 0);
                write(why, next, true, true);
            }
            Err(Trouble::Never(why)) => {
                is_over = true;
                write(why, None, true, true);
            }
        }
        if rest.is_some() {
            self.transfer.failed();
        }
        if is_over {
            self.answers.forget(&asking.id);
            if let Some(server) = &self.server {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "it goes by itself after a while"
                )]
                let _ = server.forget_answer(&asking.id);
            }
        }
        rest.map_or(Ended::Done, Ended::Rest)
    }

    /// It ended before anybody could say anything about it, so it must not count as a start.
    fn interrupted(&self, id: &str) {
        let interrupted = |record: &mut Record| {
            record.interrupted();
            Ok(())
        };
        #[expect(
            clippy::let_underscore_must_use,
            reason = "then it counts as one more start"
        )]
        let _ = self.local.change(id, interrupted);
    }

    /// Repeats a request until there is a connection, and until other questions leave enough budget.
    fn keep_trying<T>(
        &self,
        id: &str,
        step: impl Fn() -> Result<T, Trouble>,
    ) -> Result<T, Trouble> {
        let mut pause = FIRST_PAUSE;
        let mut is_first = true;
        loop {
            let trouble = match step() {
                Err(trouble @ (Trouble::Offline(_) | Trouble::Busy)) => trouble,
                result => return result,
            };
            if std::mem::take(&mut is_first) {
                // The app can be stopped many times until there is a connection.
                self.interrupted(id);
            }
            if trouble != Trouble::Busy {
                self.transfer.failed();
            }
            crate::diagnostics::record(Event::Retry {
                busy: trouble == Trouble::Busy,
                delay_ms: pause.as_millis() as u64,
            });
            if !self.wait(pause) {
                return Err(trouble);
            }
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    fn read(
        &self,
        record: &Record,
        asking: &Asking,
        provider: &dyn Provider,
    ) -> Result<(), Trouble> {
        let photo = record.photos.first().ok_or(Trouble::Over)?;
        let picture = self.picture(&photo.sha256)?;
        let read = self.keep_trying(&record.id, || provider.read_photo(asking, &picture))?;
        if self.is_over() {
            return Err(Trouble::Waits);
        }
        self.local.change(&record.id, |record| {
            record.read(&read.model, read.facts, new_id, now_ms());
            Ok(())
        })?;
        // The large copy is enough from now on.
        self.photos.was_read(&photo.sha256);
        Ok(())
    }

    fn find(
        &self,
        record: &Record,
        asking: &Asking,
        provider: Option<&dyn Provider>,
    ) -> Result<(), Trouble> {
        let area = self.keep_trying(&record.id, || self.surroundings(record, Some(FRESH)))?;
        let point = record.location.ok_or(Trouble::Over)?;
        let near = Near::of(&area, point).view();
        let ask = || match provider {
            Some(provider) => provider.find_place(asking, &record.facts, &near),
            None => Ok(None),
        };
        let (found, no_budget) = match self.keep_trying(&record.id, ask) {
            // The mapper chooses from the closest places instead.
            Err(Trouble::UsedUp) => (None, !sign(&record.facts).is_empty()),
            found => (found?, false),
        };
        if self.is_over() {
            return Err(Trouble::Waits);
        }
        self.local.change(&record.id, |record| {
            record.found(found.as_ref(), no_budget, &area, now_ms());
            Ok(())
        })?;
        Ok(())
    }

    /// The photo as the model gets it.
    fn picture(&self, sha256: &str) -> Result<ModelImage, Trouble> {
        let original = self.photos.original(sha256);
        let original = original.or_else(|| self.photos.large(sha256).map(|(_, large)| large));
        let original = original.ok_or(Trouble::Over)?;
        one_at_a_time(|| photo::for_model(&original)).map_err(|error| {
            let code = match error {
                ImageError::TooLarge => "photo_too_large",
                ImageError::Damaged(_) | ImageError::Unsupported => "photo_damaged",
            };
            Trouble::Never(Why::new(code, error))
        })
    }
}

/// None if there were too many failures.
fn pause_after(failures: u32) -> Option<Duration> {
    let seconds = PAUSES.get(failures as usize)?;
    Some(Duration::from_secs(*seconds))
}
