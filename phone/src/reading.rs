//! Reads the photos of whoever is signed in, and finds their places, on threads of its own.
//!
//! The server knows what is left to do, so nothing here has to be saved: after a restart, it asks. What
//! was cut off comes again, and what was paid for already does not cost anything. See docs/reading.md.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use pinhole_ai::{
    photo::{self, ImageError, ModelImage},
    read::{PROMPT_VERSION, SCHEMA_VERSION},
};
use pinhole_api::{
    AskForWork, Failed, FoundPlace, Models, NewReading, OWN_AI_WAITS, SignedIn, Task, ToRead, Work,
};
use uuid::Uuid;

use crate::{
    ahead,
    ai::{Ai, Choice},
    answers::Answers,
    background::Transfer,
    cache,
    chatgpt::ChatGpt,
    outbox::Outbox,
    provider::{OwnPlan, Pinhole, Provider, Trouble, Why},
    server::{Refusal, Server},
    worker::Home,
};

/// Photos that are read at once.
const READS: usize = 3;
/// One after the other, so that the first one of a walk gets the map for all others.
const FINDS: usize = 1;
/// How often the server hears that this phone still works. It waits for three minutes.
const SIGN_OF_LIFE: Duration = Duration::from_secs(50);
/// How long to wait after each failure of a task. After the last one, it is given up.
const PAUSES: [u64; 6] = [30, 2 * 60, 10 * 60, 30 * 60, 2 * 60 * 60, 6 * 60 * 60];
/// How long to wait while the provider has no money.
const UNPAID: Duration = Duration::from_secs(5 * 60);
/// While a service is down, other tasks would only fail as well.
const DOWN: Duration = Duration::from_secs(60);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// How often to look whether nobody needs this any more, while waiting.
const STEP: Duration = Duration::from_millis(250);

enum Order {
    /// There is probably something new to do.
    Look,
    /// The mapper wants it now, whatever went wrong before.
    Insist,
    /// Like `Look`, but only if nothing goes on. The list of walks says so again and again.
    LookIfIdle,
    Ended(String, Ended),
}

/// How a task came to its end on this phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    Done,
    /// Leave the provider alone for this long.
    Rest(Duration),
}

#[derive(Default)]
struct Shared {
    /// Nobody needs the results any more.
    is_over: AtomicBool,
    /// How many tasks this phone works on.
    doing: AtomicUsize,
    /// Someone asked to look, and there is no answer yet.
    is_looking: AtomicBool,
    /// Goes up whenever the server knows something new.
    changes: AtomicU64,
    /// How often someone asked to look.
    wishes: AtomicU64,
    /// The hashes of photos whose originals are not needed any more.
    read: Mutex<HashSet<String>>,
}

pub struct Reading {
    orders: Sender<Order>,
    cache: PathBuf,
    shared: Arc<Shared>,
    seen: u64,
}

/// Everything that the threads need.
#[derive(Clone)]
struct Desk {
    server: Arc<Server>,
    /// Whose photos these are, by their number on OpenStreetMap.
    osm_id: i64,
    chatgpt: Arc<ChatGpt>,
    answers: Answers,
    /// Where the mapper's choice of an AI is.
    files: PathBuf,
    phone: String,
    cache: PathBuf,
    /// Where photos are until they are uploaded.
    outbox: PathBuf,
    transfer: Arc<Transfer>,
    shared: Arc<Shared>,
}

/// The ID of this installation, by which the server knows whose tasks are whose. It is made up, and says
/// nothing about the phone.
fn phone_id(files: &Path) -> String {
    let file = files.join("phone-id");
    let known = fs::read_to_string(&file).ok();
    if let Some(known) = known.filter(|id| Uuid::parse_str(id).is_ok()) {
        return known;
    }
    let new = Uuid::new_v4().to_string();
    // Without it, tasks that were cut off by a restart wait for three minutes.
    cache::write(&file, new.as_bytes());
    new
}

impl Shared {
    fn lock_read(&self) -> MutexGuard<'_, HashSet<String>> {
        self.read.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Reading {
    /// The threads end soon after this is dropped.
    pub fn start(home: &Home, session: Option<&SignedIn>, outbox: &Outbox, cache: &Path) -> Self {
        let (orders, inbox) = channel();
        let shared = Arc::<Shared>::default();
        if let Some(SignedIn { token, osm_id, .. }) = session {
            let desk = Desk {
                server: Arc::new(Server::for_uploads(&home.address, Some(token))),
                osm_id: *osm_id,
                chatgpt: Arc::clone(&home.chatgpt),
                answers: Answers::new(&home.files, *osm_id),
                files: home.files.clone(),
                phone: phone_id(&home.files),
                cache: cache.to_owned(),
                outbox: outbox.folder().to_owned(),
                transfer: Arc::clone(&home.transfer),
                shared: Arc::clone(&shared),
            };
            let results = orders.clone();
            thread::spawn(move || desk.run(&inbox, &results));
        }
        Self {
            orders,
            cache: cache.to_owned(),
            shared,
            seen: 0,
        }
    }

    /// Moves the original of an uploaded photo to where it waits until it is read, so that it need not come
    /// back from the server. Android can delete it when it needs the space.
    pub fn keep(&self, sha256: &str, original: &Path) {
        let file = self.cache.join(ahead::unread_file(sha256));
        if fs::rename(original, &file).is_err()
            // The folder may be on another disk, or not there yet.
            && let Ok(bytes) = fs::read(original)
        {
            cache::write(&file, &bytes);
        }
        // It can be read by now.
        if self.shared.lock_read().contains(sha256) {
            forget(&self.cache, sha256);
        }
    }

    pub fn look(&self) {
        self.shared.wishes.fetch_add(1, Ordering::Relaxed);
        self.shared.is_looking.store(true, Ordering::Relaxed);
        self.order(Order::Look);
    }

    pub fn insist(&self) {
        self.shared.is_looking.store(true, Ordering::Relaxed);
        self.order(Order::Insist);
    }

    pub fn look_if_idle(&self) {
        self.order(Order::LookIfIdle);
    }

    fn order(&self, order: Order) {
        #[expect(clippy::let_underscore_must_use, reason = "nobody is signed in")]
        let _ = self.orders.send(order);
    }

    /// Whether there may be news soon.
    pub fn is_busy(&self) -> bool {
        self.shared.doing.load(Ordering::Relaxed) > 0
            || self.shared.is_looking.load(Ordering::Relaxed)
    }

    /// Whether the server knows something new since the last time.
    pub fn has_changed(&mut self) -> bool {
        let now = self.shared.changes.load(Ordering::Relaxed);
        std::mem::replace(&mut self.seen, now) != now
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.shared.is_over.store(true, Ordering::Relaxed);
        // Wakes it up.
        self.order(Order::Look);
    }
}

fn soonest(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    a.into_iter().chain(b).min()
}

impl Desk {
    fn is_over(&self) -> bool {
        self.shared.is_over.load(Ordering::Relaxed)
    }

    /// Hands out tasks to other threads until nobody needs it any more.
    fn run(&self, inbox: &Receiver<Order>, results: &Sender<Order>) {
        let (mut reading, mut finding) = (HashSet::new(), HashSet::new());
        let mut look_at = Some(Instant::now());
        let mut last_look = None::<Instant>;
        let mut rest = None::<Instant>;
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
            match order {
                Some(Order::Ended(id, ended)) => {
                    reading.remove(&id);
                    finding.remove(&id);
                    self.count(reading.len() + finding.len());
                    if let Ended::Rest(time) = ended {
                        rest = Some(rest.unwrap_or(now).max(now + time));
                    }
                    look_at = Some(now);
                    // There can be more of these, and one look is enough for all.
                    continue;
                }
                Some(order @ (Order::Look | Order::Insist)) => {
                    if matches!(order, Order::Insist) {
                        rest = None;
                    }
                    pause = FIRST_PAUSE;
                    look_at = Some(now);
                    continue;
                }
                Some(Order::LookIfIdle) => {
                    let is_new = last_look.is_none_or(|last| now - last > FIRST_PAUSE * 5);
                    if is_new && reading.is_empty() && finding.is_empty() {
                        look_at = Some(now);
                    }
                    continue;
                }
                None => {}
            }
            rest = rest.filter(|until| *until > now);
            let plan = self.chatgpt.plan(self.osm_id);
            let used = Choice::load(&self.files, self.osm_id).used(plan.is_some());
            let own_ai = used == Some(Ai::ChatGpt);
            let stop = plan.filter(|_| own_ai).and_then(|plan| plan.stop);
            // After a pause, one question is enough to find out whether the plan works again.
            let is_trial = stop.is_some_and(|stop| stop.lasts() == Some(Duration::ZERO));
            let is_stopped = stop.is_some() && !is_trial || used.is_none();
            let free = |most: usize, taken: usize| match rest {
                Some(_) => 0,
                None if is_stopped => 0,
                None if is_trial => 1_usize.saturating_sub(reading.len() + finding.len()) as u32,
                None => (most - taken) as u32,
            };
            let ask = AskForWork {
                phone: self.phone.clone(),
                doing: reading.iter().chain(&finding).cloned().collect(),
                reads: free(READS, reading.len()),
                finds: free(FINDS, finding.len()),
            };
            let wishes = self.shared.wishes.load(Ordering::Relaxed);
            last_look = Some(now);
            let Work {
                tasks,
                left,
                again_in_ms,
                models,
            } = match self.look(&ask, own_ai) {
                Ok(work) => work,
                // The worker notices as well, and starts over or waits for an update.
                Err(refusal) if matches!(refusal.status, 401 | 426) => return,
                Err(_) => {
                    self.transfer.failed();
                    look_at = Some(Instant::now() + pause);
                    pause = (pause * 2).min(LONGEST_PAUSE);
                    continue;
                }
            };
            pause = FIRST_PAUSE;
            // Photos that arrived since then are not in the answer.
            let is_complete = self.shared.wishes.load(Ordering::Relaxed) == wishes;
            // Nothing goes on until there is an AI again, so Android need not keep the app running.
            let left = if is_stopped { 0 } else { left };
            self.transfer.reads(left as usize, is_complete);
            for task in tasks {
                let list = if task.photo.is_some() {
                    &mut reading
                } else {
                    &mut finding
                };
                list.insert(task.id.clone());
                let (desk, models, results) = (self.clone(), models.clone(), results.clone());
                thread::spawn(move || {
                    let ended = desk.work_on(&task, &models, own_ai);
                    #[expect(clippy::let_underscore_must_use, reason = "nobody needs it any more")]
                    let _ = results.send(Order::Ended(task.id, ended));
                });
            }
            let doing = reading.len() + finding.len();
            self.count(doing);
            self.shared.is_looking.store(false, Ordering::Relaxed);
            if doing == 0 && left > 0 {
                // Everything waits, so Android need not keep the app running for long.
                self.transfer.failed();
            }
            let now = Instant::now();
            let sign_of_life = (doing > 0 || left > 0).then(|| now + SIGN_OF_LIFE);
            let again = again_in_ms.map(|ms| now + Duration::from_millis(ms) + STEP);
            let plan_again = stop
                .and_then(|stop| stop.lasts())
                .map(|time| now + time + STEP);
            let plan_again = plan_again.filter(|_| is_stopped);
            look_at = soonest(soonest(sign_of_life, plan_again), soonest(again, rest));
        }
    }

    fn look(&self, ask: &AskForWork, own_ai: bool) -> Result<Work, Refusal> {
        let work = self.server.work(ask, own_ai);
        // Whoever counts on news from here gets them in the next moment.
        if work.as_ref().map_or(true, |work| work.tasks.is_empty()) {
            self.shared.is_looking.store(false, Ordering::Relaxed);
        }
        work
    }

    fn count(&self, doing: usize) {
        self.shared.doing.store(doing, Ordering::Relaxed);
        self.shared.changes.fetch_add(1, Ordering::Relaxed);
    }

    /// Does a task, or tells the server why not. Without a connection, it tries again until there is one.
    fn work_on(&self, task: &Task, models: &Models, own_ai: bool) -> Ended {
        let pinhole = Pinhole {
            server: &self.server,
            models,
        };
        // An answer that is saved here counts, also if the plan was disconnected in the meantime.
        let provider: &dyn Provider = if own_ai || self.answers.is_there(&task.id) {
            &OwnPlan {
                chatgpt: &self.chatgpt,
                osm_id: self.osm_id,
                answers: &self.answers,
                pinhole,
            }
        } else {
            &pinhole
        };
        let done = match &task.photo {
            Some(photo) => self.read(task, photo, provider),
            None => self.find(task, provider),
        };
        let mut is_over = matches!(done, Ok(()) | Err(Trouble::Over));
        let (failed, rest) = match done {
            Ok(()) => {
                self.transfer.worked();
                (None, None)
            }
            // There is nobody to tell, or nothing to say.
            Err(Trouble::Over | Trouble::UsedUp | Trouble::Offline(_) | Trouble::Busy) => {
                (None, None)
            }
            // It is free again at once, for whatever this phone uses then.
            Err(Trouble::Waits) => {
                let why = Why::new(OWN_AI_WAITS, "");
                (Some(failed(why, Some(Duration::ZERO), false)), None)
            }
            Err(Trouble::Unpaid(why)) => {
                let pause = UNPAID.max(why.at_least.unwrap_or_default());
                (Some(failed(why, Some(pause), false)), Some(pause))
            }
            Err(Trouble::Later(why)) => {
                let next = pause_after(task.failures);
                let next = next.map(|pause| pause.max(why.at_least.unwrap_or_default()));
                let rest = next.unwrap_or(DOWN).min(DOWN);
                (Some(failed(why, next, true)), Some(rest))
            }
            Err(Trouble::Once(why)) => {
                let next = pause_after(task.failures).filter(|_| task.failures == 0);
                (Some(failed(why, next, true)), None)
            }
            Err(Trouble::Never(why)) => (Some(failed(why, None, true)), None),
        };
        if rest.is_some() {
            self.transfer.failed();
        }
        if let Some(why) = &failed {
            is_over |= why.again_in_ms.is_none();
            #[expect(
                clippy::let_underscore_must_use,
                reason = "then the server hears that this phone does not work on it any more"
            )]
            let _ = self.keep_trying(|| self.server.failed(&task.id, why).map_err(Trouble::from));
        }
        if is_over {
            self.answers.forget(&task.id);
        }
        if let Some(photo) = &task.photo
            && is_over
        {
            self.shared.lock_read().insert(photo.sha256.clone());
            forget(&self.cache, &photo.sha256);
        }
        rest.map_or(Ended::Done, Ended::Rest)
    }

    /// Repeats a request until there is a connection, and until other questions leave enough budget.
    fn keep_trying<T>(&self, step: impl Fn() -> Result<T, Trouble>) -> Result<T, Trouble> {
        let mut pause = FIRST_PAUSE;
        loop {
            let trouble = match step() {
                Err(trouble @ (Trouble::Offline(_) | Trouble::Busy)) => trouble,
                result => return result,
            };
            if trouble != Trouble::Busy {
                self.transfer.failed();
            }
            let until = Instant::now() + pause;
            while Instant::now() < until {
                if self.is_over() {
                    return Err(trouble);
                }
                thread::sleep(STEP);
            }
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    fn read(&self, task: &Task, photo: &ToRead, provider: &dyn Provider) -> Result<(), Trouble> {
        let picture = self.keep_trying(|| self.picture(photo))?;
        let read = self.keep_trying(|| provider.read_photo(task, &picture))?;
        let reading = NewReading {
            photo_id: photo.id.clone(),
            model: read.model,
            prompt_version: PROMPT_VERSION,
            schema_version: SCHEMA_VERSION,
            sent_sha256: picture.sha256,
            sent_width: picture.width,
            sent_height: picture.height,
            facts: read.facts,
        };
        self.keep_trying(|| Ok(self.server.was_read(&task.id, &reading)?))
    }

    fn find(&self, task: &Task, provider: &dyn Provider) -> Result<(), Trouble> {
        let to_find = self.keep_trying(|| {
            loop {
                if let Some(to_find) = self.server.to_find(&task.id)? {
                    return Ok(to_find);
                }
            }
        })?;
        let found = self
            .keep_trying(|| provider.find_place(task, &to_find.facts, &to_find.places))
            .or_else(|trouble| match trouble {
                // The mapper chooses from the closest places instead.
                Trouble::UsedUp => Ok(None),
                trouble => Err(trouble),
            })?;
        let found = FoundPlace { found };
        self.keep_trying(|| Ok(self.server.was_found(&task.id, &found)?))
    }

    /// The photo as it was picked, if it is still here. The server can hand it out in the moment before the
    /// worker hears that it has arrived, and moves it.
    fn original(&self, sha256: &str) -> Option<Vec<u8>> {
        let kept = || fs::read(self.cache.join(ahead::unread_file(sha256))).ok();
        let waiting = || {
            let waiting = Outbox::new(self.outbox.clone()).waiting().ok()?;
            let photo = waiting.into_iter().find(|photo| photo.sha256 == sha256)?;
            fs::read(photo.path).ok()
        };
        kept().or_else(waiting).or_else(kept)
    }

    /// The photo as the model gets it, from this phone if it is still here.
    fn picture(&self, photo: &ToRead) -> Result<ModelImage, Trouble> {
        /// Decoded photos need much memory, so there is only one at a time.
        static TURN: Mutex<()> = Mutex::new(());
        if let Some(original) = self.original(&photo.sha256) {
            let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
            if let Ok(picture) = photo::for_model(&original) {
                return Ok(picture);
            }
            // The server has another copy, and knows what is wrong if there is something.
        }
        let jpeg = self.server.for_reading(&photo.id).map_err(|refusal| {
            let code = match refusal.code.as_str() {
                "invalid_image" | "unsupported_image" => "photo_damaged",
                known @ ("photo_too_large" | "photo_purged") => known,
                _ => return refusal.into(),
            };
            Trouble::Never(Why::new(code, refusal.detail))
        })?;
        photo::as_sent(jpeg).map_err(|error: ImageError| {
            // It was cut off on the way.
            Trouble::Offline(error.to_string())
        })
    }
}

fn forget(cache: &Path, sha256: &str) {
    #[expect(clippy::let_underscore_must_use, reason = "it only takes up space")]
    let _ = fs::remove_file(cache.join(ahead::unread_file(sha256)));
}

/// None if there were too many failures.
fn pause_after(failures: u32) -> Option<Duration> {
    let seconds = PAUSES.get(failures as usize)?;
    Some(Duration::from_secs(*seconds))
}

fn failed(why: Why, next: Option<Duration>, counts: bool) -> Failed {
    Failed {
        code: why.code,
        detail: why.detail,
        again_in_ms: next.map(|pause| u64::try_from(pause.as_millis()).unwrap_or(u64::MAX)),
        counts,
    }
}
