//! Everything that needs our server, except for the AI: it gets once what the server had before, hands over
//! finished edits, and finds out how they end. See docs/local-first.md.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use pinhole_api::{Account, SignedIn, TicketState};
use pinhole_core::{
    edit::{Fate, Handover},
    record::{CHANGED, Record, Sending},
};

use crate::{
    cache,
    connection::{Connection, Service},
    edits::{Answer, Wish},
    local::{self, Local, now_ms},
    photos::Photos,
    server::{Error, Refusal, Server},
    session,
    worker::{Home, News, Nudge, Tell},
};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// How often to ask how an edit gets on while the app is on the screen.
const WHILE_BUSY: Duration = Duration::from_secs(2);
/// The server tries again to send what it could not, but not all the time.
const WHILE_STUCK: Duration = Duration::from_secs(15);

enum Order {
    Look,
    /// Also ask about the account.
    Refresh,
}

/// How the session is, if the server said something about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    SignedOut,
    TooOld,
}

#[derive(Default)]
struct Shared {
    is_over: AtomicBool,
    is_visible: AtomicBool,
    is_imported: AtomicBool,
    verdict: Mutex<Option<Verdict>>,
}

pub struct Courier {
    orders: Sender<Order>,
    shared: Arc<Shared>,
    wishes: Sender<Vec<Wish>>,
}

struct Desk {
    local: Arc<Local>,
    server: Server,
    photos: Photos,
    connection: Arc<Connection>,
    nudge: Nudge,
    tell: Tell,
    shared: Arc<Shared>,
    /// Edits that the server has, as far as this app knows since it was started.
    handed: HashSet<String>,
    has_account: bool,
}

/// Why it does not go on now.
enum Trouble {
    /// Until there is a connection.
    Later(Refusal),
    Verdict(Verdict),
    /// This phone cannot save.
    Unsaved,
}

impl From<Refusal> for Trouble {
    fn from(refusal: Refusal) -> Self {
        match refusal.status {
            401 => Self::Verdict(Verdict::SignedOut),
            426 => Self::Verdict(Verdict::TooOld),
            _ => Self::Later(refusal),
        }
    }
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        match error {
            Error::SignedOut => Self::Verdict(Verdict::SignedOut),
            Error::TooOld => Self::Verdict(Verdict::TooOld),
            error => Self::Later(Refusal {
                status: 0,
                code: String::new(),
                detail: error.to_string(),
                wait: None,
            }),
        }
    }
}

impl From<local::Error> for Trouble {
    fn from(_: local::Error) -> Self {
        Self::Unsaved
    }
}

impl Courier {
    /// The threads end soon after this is dropped. Without a session, there is nothing to do for them.
    pub fn start(
        home: &Home,
        session: Option<&SignedIn>,
        local: &Arc<Local>,
        photos: &Photos,
        nudge: &Nudge,
    ) -> Self {
        let (orders, inbox) = channel();
        let (wishes, wanted) = channel();
        let shared = Arc::<Shared>::default();
        shared.is_visible.store(true, Ordering::Relaxed);
        if let Some(session) = session {
            let server = || Server::new(&home.address, Some(&session.token));
            let desk = Desk {
                local: Arc::clone(local),
                server: server(),
                photos: photos.clone(),
                connection: Arc::clone(&home.connection),
                nudge: Arc::clone(nudge),
                tell: Arc::clone(&home.tell),
                shared: Arc::clone(&shared),
                handed: HashSet::new(),
                has_account: false,
            };
            thread::spawn(move || desk.run(&inbox));
            let (server, tell, over) = (server(), Arc::clone(&home.tell), Arc::clone(&shared));
            let file = edits_file(&home.cache, session.osm_id);
            thread::spawn(move || read_edits(&server, &wanted, &file, &tell, &over));
        }
        Self {
            orders,
            shared,
            wishes,
        }
    }

    fn order(&self, order: Order) {
        #[expect(clippy::let_underscore_must_use, reason = "nobody is signed in")]
        let _ = self.orders.send(order);
    }

    /// There is probably something to hand over.
    pub fn look(&self) {
        self.order(Order::Look);
    }

    pub fn set_visible(&self, visible: bool) {
        self.shared.is_visible.store(visible, Ordering::Relaxed);
        if visible {
            self.order(Order::Refresh);
        }
    }

    /// Whether everything from the server is here.
    pub fn is_imported(&self) -> bool {
        self.shared.is_imported.load(Ordering::Relaxed)
    }

    pub fn verdict(&self) -> Option<Verdict> {
        *self
            .shared
            .verdict
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// All that the pages about the mapper's edits want now, most urgent first.
    pub fn want_edits(&self, wishes: Vec<Wish>) {
        #[expect(clippy::let_underscore_must_use, reason = "nobody is signed in")]
        let _ = self.wishes.send(wishes);
    }
}

impl Drop for Courier {
    fn drop(&mut self) {
        self.shared.is_over.store(true, Ordering::Relaxed);
        self.look();
    }
}

impl Desk {
    fn run(mut self, inbox: &Receiver<Order>) {
        let mut next = Some(Instant::now());
        let mut pause = FIRST_PAUSE;
        loop {
            let order = match next {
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
            if self.shared.is_over.load(Ordering::Relaxed) {
                return;
            }
            if let Some(order) = order {
                self.has_account &= !matches!(order, Order::Refresh);
                pause = FIRST_PAUSE;
                next = Some(Instant::now());
                continue;
            }
            let start = Instant::now();
            next = match self.look() {
                Ok(next) => {
                    if self.connection.works(Service::Pinhole) {
                        (self.nudge)();
                    }
                    pause = FIRST_PAUSE;
                    next.map(|wait| Instant::now() + wait)
                }
                Err(Trouble::Verdict(verdict)) => {
                    let mut known = self
                        .shared
                        .verdict
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    *known = Some(verdict);
                    drop(known);
                    (self.nudge)();
                    return;
                }
                Err(trouble) => {
                    if let Trouble::Later(refusal) = &trouble {
                        self.connection
                            .fails(Service::Pinhole, start, &refusal.detail);
                        (self.nudge)();
                    }
                    let wait = pause;
                    pause = (pause * 2).min(LONGEST_PAUSE);
                    Some(Instant::now() + wait)
                }
            };
        }
    }

    /// Does all there is, and says when to look again.
    fn look(&mut self) -> Result<Option<Duration>, Trouble> {
        if !self.shared.is_imported.load(Ordering::Relaxed) {
            if !self.local.is_imported()? {
                let export = self.server.export()?;
                self.local.import(export)?;
            }
            self.shared.is_imported.store(true, Ordering::Relaxed);
            (self.nudge)();
        }
        if !self.has_account {
            let account: Account = self.server.account()?;
            self.has_account = true;
            (self.tell)(News::Account(account));
        }
        let mut ready = self.local.each(|record| {
            (record.state == TicketState::Ready && record.sending.is_some()).then(|| record.clone())
        });
        ready.sort_by(|a, b| (a.updated_at, &a.id).cmp(&(b.updated_at, &b.id)));
        let (mut waits, mut is_stuck) = (false, false);
        for record in ready {
            if let Some(problem) = self.send(&record)? {
                waits = true;
                is_stuck |= problem.is_some();
            }
        }
        let is_visible = self.shared.is_visible.load(Ordering::Relaxed);
        let pause = if is_stuck { WHILE_STUCK } else { WHILE_BUSY };
        // The server sends it, whether anybody asks or not.
        Ok((waits && is_visible).then_some(pause))
    }

    /// Hands an edit over, or asks how it gets on. None once that is over, and otherwise its problem.
    fn send(&mut self, record: &Record) -> Result<Option<Option<String>>, Trouble> {
        let Some(Sending { id, payload }) = &record.sending else {
            return Ok(None);
        };
        let answer = if self.handed.contains(id) {
            match self.server.fate(id) {
                // The server went back to an older copy of its database.
                Err(refusal) if refusal.code == "no_handover" => {
                    self.handed.remove(id);
                    return Ok(Some(None));
                }
                answer => answer,
            }
        } else {
            let edit = Handover {
                walk_id: record.walk_id.clone(),
                ticket_id: record.id.clone(),
                payload: payload.clone(),
                seen: record.object.clone(),
            };
            self.server.publish(id, &edit)
        };
        let now = now_ms();
        let is_it = |record: &Record| {
            record
                .sending
                .as_ref()
                .is_some_and(|sending| sending.id == *id)
        };
        // What the map says now comes first. If the app is stopped in between, the server is asked again.
        match answer {
            Ok(Fate::Waiting { problem }) => {
                self.handed.insert(id.clone());
                let code = problem.clone();
                self.change(record, |record| record.waits(code.as_deref()))?;
                return Ok(Some(problem));
            }
            Ok(Fate::Sent {
                url, now: there, ..
            }) => {
                let gone = payload.replaces.as_ref().map(|old| old.object);
                self.local.change_areas(gone, there.as_ref())?;
                self.change(record, |record| record.sent(url, now))?;
                // Nobody reads it any more, so the large copy is enough.
                for photo in &record.photos {
                    self.photos.was_read(&photo.sha256);
                }
            }
            Ok(Fate::Back { why, .. }) if why == "rejected" => {
                self.change(record, |record| record.refused(&why, now))?;
            }
            Ok(Fate::Back { why, now: there }) => {
                let seen = record.object.as_ref().map(|object| object.object);
                let gone = seen.filter(|_| there.is_none() && why == CHANGED);
                self.local.change_areas(gone, there.as_ref())?;
                self.change(record, |record| {
                    if is_it(record) {
                        record.check_again(there.as_ref(), &why, now);
                    }
                })?;
            }
            Err(refusal) if matches!(refusal.status, 0 | 401 | 408 | 426 | 429 | 500..) => {
                return Err(refusal.into());
            }
            Err(refusal) => {
                let why = match refusal.code.as_str() {
                    "sent_elsewhere" => "sent_elsewhere",
                    _ => "rejected",
                };
                self.change(record, |record| record.refused(why, now))?;
            }
        }
        Ok(None)
    }

    fn change(&self, record: &Record, step: impl FnOnce(&mut Record)) -> Result<(), Trouble> {
        let changed = self.local.change(&record.id, |record| {
            step(record);
            Ok(())
        });
        match changed {
            Err(local::Trouble::Failed(_)) => return Err(Trouble::Unsaved),
            Ok((after, ())) if after != *record => (self.nudge)(),
            _ => {}
        }
        Ok(())
    }
}

/// Where the newest edits of a mapper are, to show them at once the next time.
pub fn edits_file(cache: &Path, osm_id: i64) -> PathBuf {
    cache.join(session::folder(osm_id)).join("edits.json")
}

/// Reads what the mapper has changed on the map, for the pages about that.
fn read_edits(
    server: &Server,
    wanted: &Receiver<Vec<Wish>>,
    file: &Path,
    tell: &Tell,
    shared: &Shared,
) {
    let mut wishes = Vec::new();
    let mut pause = FIRST_PAUSE;
    loop {
        // The newest list replaces the others.
        let news = if wishes.is_empty() {
            wanted.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            wanted.recv_timeout(Duration::ZERO)
        };
        match news {
            Ok(new) => {
                wishes = new;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let wish: Wish = wishes[0].clone();
        let answer = match &wish {
            Wish::Newest => told(server.edits(None)).map(Answer::Edits),
            Wish::Before(time) => told(server.edits(Some(time))).map(Answer::Edits),
            Wish::Detail(id) => told(server.edit(*id).map(Box::new)).map(Answer::Detail),
        };
        if shared.is_over.load(Ordering::Relaxed) {
            return;
        }
        match answer {
            Ok(answer) => {
                wishes.remove(0);
                pause = FIRST_PAUSE;
                if let (Wish::Newest, Answer::Edits(Ok(edits))) = (&wish, &answer) {
                    cache::write_json(file, edits);
                }
                tell(News::Edits(wish, answer));
            }
            // The other thread notices the end of a session as well.
            Err(Error::SignedOut | Error::TooOld) => return,
            Err(_) => {
                match wanted.recv_timeout(pause) {
                    Ok(new) => wishes = new,
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                pause = (pause * 2).min(LONGEST_PAUSE);
            }
        }
    }
}

/// An answer that the mapper has to hear of, also if it is a refusal. Everything else is an error, after which
/// it is tried again.
fn told<T>(answer: Result<T, Error>) -> Result<Result<T, String>, Error> {
    match answer {
        Err(error) if error.is_general() => Err(error),
        answer => Ok(answer.map_err(|error| error.to_string())),
    }
}
