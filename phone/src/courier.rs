//! Everything that needs our server, except for the AI: it gets once what the server had before, asks how much of
//! the AI is left, and finds out how those edits end that the server had accepted before phones sent them
//! themselves. Whoever has none of these and does not use Pinhole AI never causes a request. See
//! docs/publishing.md.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use pinhole_api::{Account, SignedIn};
use pinhole_core::{
    edit::{Fate, Published, RETURNED},
    record::{Record, SentBy},
    send::REJECTED,
};

use crate::{
    connection::{Connection, Service},
    local::{self, Local, now_ms},
    photos::Photos,
    publisher::{came_back, is_there},
    server::{Error, Refusal, Server},
    worker::{Home, News, Nudge, Tell},
};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// How often to ask how the server's edits get on while the app is on the screen.
const WHILE_BUSY: Duration = Duration::from_secs(2);
/// The server tries again to send what it could not, but not all the time.
const WHILE_STUCK: Duration = Duration::from_secs(15);
/// The server is sending it.
const WITH_SERVER: &str = "with_server";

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
    /// The session that was only for fetching what the server had is not needed any more.
    is_errand_over: AtomicBool,
    /// An edit is this phone's to send now.
    has_returned: AtomicBool,
    verdict: Mutex<Option<Verdict>>,
}

pub struct Courier {
    orders: Sender<Order>,
    shared: Arc<Shared>,
}

struct Desk {
    local: Arc<Local>,
    server: Server,
    /// Who uses Pinhole AI, by their number on OpenStreetMap.
    osm_id: Option<i64>,
    /// Somebody who does not, but of whom the server still has something.
    errand: Option<(i64, Server)>,
    photos: Photos,
    connection: Arc<Connection>,
    nudge: Nudge,
    tell: Tell,
    shared: Arc<Shared>,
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
    /// The thread ends soon after this is dropped.
    pub fn start(
        home: &Home,
        session: Option<&SignedIn>,
        errand: Option<&SignedIn>,
        local: &Arc<Local>,
        photos: &Photos,
        nudge: &Nudge,
    ) -> Self {
        let (orders, inbox) = channel();
        let shared = Arc::<Shared>::default();
        shared.is_visible.store(true, Ordering::Relaxed);
        let desk = Desk {
            local: Arc::clone(local),
            server: Server::new(&home.address, session.map(|session| session.token.as_str())),
            osm_id: session.map(|session| session.osm_id),
            errand: errand.map(|errand| {
                let server = Server::new(&home.address, Some(&errand.token));
                (errand.osm_id, server)
            }),
            photos: photos.clone(),
            connection: Arc::clone(&home.connection),
            nudge: Arc::clone(nudge),
            tell: Arc::clone(&home.tell),
            shared: Arc::clone(&shared),
            has_account: false,
        };
        thread::spawn(move || desk.run(&inbox));
        Self { orders, shared }
    }

    fn order(&self, order: Order) {
        #[expect(clippy::let_underscore_must_use, reason = "the session is over")]
        let _ = self.orders.send(order);
    }

    fn look(&self) {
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

    /// Whether the session that was only for fetching what the server had can end.
    pub fn is_errand_over(&self) -> bool {
        self.shared.is_errand_over.load(Ordering::Relaxed)
    }

    /// Whether there is something for the publisher that the server does not send. Says so once.
    pub fn has_returned(&self) -> bool {
        self.shared.has_returned.swap(false, Ordering::Relaxed)
    }

    pub fn verdict(&self) -> Option<Verdict> {
        *self
            .shared
            .verdict
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
        if let Some((osm_id, server)) = &self.errand {
            match self.fetch(*osm_id, server) {
                // Then only another sign-in can fetch it.
                Ok(()) | Err(Trouble::Verdict(Verdict::SignedOut)) => {}
                Err(trouble) => return Err(trouble),
            }
            self.errand = None;
            self.shared.is_errand_over.store(true, Ordering::Relaxed);
            (self.nudge)();
        }
        if let Some(osm_id) = self.osm_id {
            self.catch_up(osm_id)?;
        }
        let theirs = self.local.each(|record| {
            let sending = record.on_its_way()?;
            (sending.by == SentBy::Server).then(|| (sending.id.clone(), record.clone()))
        });
        let (mut waits, mut is_stuck) = (false, false);
        for (id, record) in theirs {
            if let Some(problem) = self.ask(&id, &record)? {
                waits = true;
                is_stuck |= problem != WITH_SERVER;
            }
        }
        let is_visible = self.shared.is_visible.load(Ordering::Relaxed);
        let pause = if is_stuck { WHILE_STUCK } else { WHILE_BUSY };
        // The server sends it, whether anybody asks or not.
        Ok((waits && is_visible).then_some(pause))
    }

    /// Gets once what the server had of someone before phones kept everything.
    fn fetch(&self, osm_id: i64, server: &Server) -> Result<(), Trouble> {
        if !self.local.is_imported(osm_id)? {
            self.local.import(server.export()?, osm_id)?;
            (self.nudge)();
        }
        if !self.local.knows_changesets(osm_id)? {
            self.local.add_changesets(&server.changesets()?)?;
            self.local.set_knows_changesets(osm_id)?;
        }
        Ok(())
    }

    /// Gets what the server knows about whoever uses Pinhole AI.
    fn catch_up(&mut self, osm_id: i64) -> Result<(), Trouble> {
        if !self.shared.is_imported.load(Ordering::Relaxed) {
            self.fetch(osm_id, &self.server)?;
            self.shared.is_imported.store(true, Ordering::Relaxed);
            (self.nudge)();
        }
        if !self.has_account {
            let account: Account = self.server.account()?;
            self.has_account = true;
            (self.tell)(News::Account(account));
        }
        Ok(())
    }

    /// Asks how an edit gets on that the server may have. None once that is over, and otherwise its problem.
    fn ask(&self, id: &str, record: &Record) -> Result<Option<String>, Trouble> {
        let now = now_ms();
        match self.server.fate(id) {
            Ok(Fate::Waiting { problem }) => {
                let code = problem.unwrap_or_else(|| WITH_SERVER.into());
                self.change(record, |record| record.waits(Some(&code)))?;
                return Ok(Some(code));
            }
            Ok(Fate::Sent {
                url,
                now: there,
                changeset,
                ..
            }) => {
                let ticket_id = record.id.clone();
                let published = changeset.map(|changeset| Published {
                    changeset,
                    ticket_id,
                });
                self.local.add_changesets(published.as_slice())?;
                is_there(&self.local, &self.photos, record, url, there.as_ref())?;
            }
            Ok(Fate::Back { why, .. }) if why == RETURNED => self.take_back(record)?,
            Ok(Fate::Back { why, .. }) if why == REJECTED => {
                self.change(record, |record| record.refused(&why, now))?;
            }
            Ok(Fate::Back { why, now: there }) => {
                came_back(&self.local, record, &why, there.as_ref())?;
            }
            // It never arrived, and the server does not accept any more.
            Err(refusal) if refusal.code == "no_handover" => self.take_back(record)?,
            // Nobody knows, so nobody may send it.
            Err(refusal) => return Err(refusal.into()),
        }
        (self.nudge)();
        Ok(None)
    }

    fn take_back(&self, record: &Record) -> Result<(), Trouble> {
        self.change(record, Record::send_from_here)?;
        self.shared.has_returned.store(true, Ordering::Relaxed);
        Ok(())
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
