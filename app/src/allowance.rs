//! Asks our server how much of Pinhole AI is left for this phone, and hears from it whether the phone may still use
//! it. Whoever does not use Pinhole AI never causes a request.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use pinhole_protocol::Activated;

use crate::{
    connection::{Connection, Service},
    server::{Error, Server},
    worker::{Home, News, Nudge, Tell},
};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// Why this phone cannot use Pinhole AI any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    SignedOut,
    TooOld,
}

type Shared = Arc<Mutex<Option<Verdict>>>;

pub struct Allowance {
    orders: Sender<()>,
    verdict: Shared,
}

struct Desk {
    server: Server,
    connection: Arc<Connection>,
    nudge: Nudge,
    tell: Tell,
    verdict: Shared,
}

impl Allowance {
    /// Without `active`, it does nothing. The thread ends soon after this is dropped.
    pub fn start(home: &Home, active: Option<&Activated>, nudge: &Nudge) -> Self {
        let (orders, inbox) = channel();
        let verdict = Shared::default();
        if let Some(active) = active {
            let desk = Desk {
                server: Server::new(&home.address, Some(&active.token)),
                connection: Arc::clone(&home.connection),
                nudge: Arc::clone(nudge),
                tell: Arc::clone(&home.tell),
                verdict: Arc::clone(&verdict),
            };
            thread::spawn(move || desk.run(&inbox));
        }
        Self { orders, verdict }
    }

    /// Asks again.
    pub fn refresh(&self) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "Pinhole AI is off, or there is a verdict"
        )]
        let _ = self.orders.send(());
    }

    pub fn verdict(&self) -> Option<Verdict> {
        *self.verdict.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Desk {
    fn run(self, inbox: &Receiver<()>) {
        let mut next = Some(Instant::now());
        let mut pause = FIRST_PAUSE;
        loop {
            let ordered = match next {
                Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match ordered {
                Ok(()) => {
                    pause = FIRST_PAUSE;
                    next = Some(Instant::now());
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            let start = Instant::now();
            next = match self.server.device() {
                Ok(device) => {
                    (self.tell)(News::Device(device));
                    if self.connection.works(Service::Pinhole) {
                        (self.nudge)();
                    }
                    pause = FIRST_PAUSE;
                    None
                }
                Err(Error::SignedOut) => return self.ends(Verdict::SignedOut),
                Err(Error::TooOld) => return self.ends(Verdict::TooOld),
                Err(error) => {
                    let why = error.to_string();
                    self.connection.fails(Service::Pinhole, start, &why);
                    (self.nudge)();
                    let wait = pause;
                    pause = (pause * 2).min(LONGEST_PAUSE);
                    Some(Instant::now() + wait)
                }
            };
        }
    }

    fn ends(&self, verdict: Verdict) {
        *self.verdict.lock().unwrap_or_else(PoisonError::into_inner) = Some(verdict);
        (self.nudge)();
    }
}
