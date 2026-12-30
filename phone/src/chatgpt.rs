//! The mapper's own ChatGPT plan: what the phone knows about it, and access to it.
//!
//! All of it stays on this phone, in the system's safe place for secrets. Our server never gets a token,
//! and hears neither whose plan it is nor why it does not work. Each mapper has a plan of their own here, by
//! their number on OpenStreetMap, so nobody uses the plan of someone who was signed in before.

mod openai;

use std::{
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use rune::credentials::Credentials;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    provider::{Trouble, Why},
    server, session,
};
use openai::{Failure, OpenAi};

const SERVICE: &str = "me.ascrazy.pinhole.chatgpt";
/// Only an app for a real server can reach OpenAI. All others use the stand-in of `scripts/dev`, which has
/// the next port after the backend. `PINHOLE_OPENAI=real` makes an exception for a trial.
const ASKS_OPENAI: bool = server::IS_REAL || option_env!("PINHOLE_OPENAI").is_some();
/// Access is renewed when it ends within this time, so that it lasts for a whole answer.
const MARGIN: i64 = 5 * 60 * 1000;
/// How long to leave a plan alone whose limit is reached, if OpenAI does not say how long that is.
const LIMITED: Duration = Duration::from_secs(15 * 60);
/// OpenAI may name a short pause for something else than the plan's limit.
const LONG: Duration = Duration::from_secs(60);
/// OpenAI cannot be reached for this long before the app says so.
const PATIENCE: Duration = Duration::from_secs(20);

/// Why a plan cannot be used, until the mapper does something or time passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    /// The limit of the plan is reached, or the one that the mapper set for this app.
    Limit {
        /// When there is more, if OpenAI said so. In milliseconds since 1970, as all times here.
        until: Option<i64>,
        /// When to try it again.
        again_at: i64,
    },
    /// The sign-in is over, for example because the mapper took it back in ChatGPT's settings.
    Ended,
    /// OpenAI does not let this account use its plan in other apps.
    NotAllowed,
    /// OpenAI does not take what the app asks for, such as one of the models.
    Unsupported,
}

/// A plan that is connected, as the app shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Whose it is.
    pub email: String,
    pub stop: Option<Stop>,
    /// Whether this phone has not reached OpenAI for a while.
    pub is_unreachable: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Tokens {
    access: String,
    refresh: String,
    until: i64,
}

/// What is saved about the plan of one mapper.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    /// The registration of this app with their ChatGPT account. OpenAI wants to see the same one again.
    client_id: Option<String>,
    /// Who they are for OpenAI.
    subject: String,
    email: String,
    /// None if they have to sign in again.
    tokens: Option<Tokens>,
    stop: Option<Stop>,
}

impl Record {
    /// Whether the mapper wants this plan to be used, even if it cannot be used right now.
    fn is_connected(&self) -> bool {
        self.tokens.is_some() || self.stop == Some(Stop::Ended)
    }
}

/// For everyone on this phone. There is only one, so that two threads never renew the same access.
pub struct ChatGpt {
    openai: OpenAi,
    credentials: Credentials,
    turn: Mutex<()>,
    /// Goes up whenever there is something new to show.
    changes: AtomicU64,
    unreachable_since: Mutex<Option<Instant>>,
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    millis(since.unwrap_or_default())
}

fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

impl Stop {
    fn limit(wait: Option<Duration>) -> Self {
        let wait = wait.filter(|wait| *wait >= LONG);
        Self::Limit {
            until: wait.map(|wait| now() + millis(wait)),
            again_at: now() + millis(wait.unwrap_or(LIMITED)),
        }
    }

    /// How long it lasts from now on. None if only the mapper can end it.
    pub fn lasts(&self) -> Option<Duration> {
        match self {
            Self::Limit { again_at, .. } => Some(Duration::from_millis(
                u64::try_from(again_at - now()).unwrap_or(0),
            )),
            Self::Ended | Self::NotAllowed | Self::Unsupported => None,
        }
    }
}

impl ChatGpt {
    /// `openai` is the address of a stand-in, or None for OpenAI itself.
    pub fn new(openai: Option<&str>, credentials: Credentials) -> Self {
        Self {
            openai: OpenAi::new(openai),
            credentials,
            turn: Mutex::default(),
            changes: AtomicU64::default(),
            unreachable_since: Mutex::default(),
        }
    }

    /// For the app as it was built.
    pub fn of_this_app(credentials: Credentials) -> Self {
        let port = server::ADDRESS.rsplit(':').next();
        let port = port
            .and_then(|port| port.parse::<u16>().ok())
            .unwrap_or(8700);
        let stand_in = format!("http://127.0.0.1:{}/openai", port.wrapping_add(1));
        Self::new((!ASKS_OPENAI).then_some(stand_in.as_str()), credentials)
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn load(&self, osm_id: i64) -> Option<Record> {
        let found = self
            .credentials
            .read_account(SERVICE, &session::folder(osm_id));
        serde_json::from_slice(found.ok()??.secret()).ok()
    }

    /// Best effort. If it fails, the mapper has to sign in again some day.
    fn save(&self, osm_id: i64, record: &Record) {
        if let Ok(secret) = serde_json::to_vec(record) {
            #[expect(clippy::let_underscore_must_use, reason = "see above")]
            let _ = self
                .credentials
                .write_account(SERVICE, &session::folder(osm_id), &secret);
        }
        self.changes.fetch_add(1, Ordering::Relaxed);
    }

    /// Goes up whenever [`Self::plan`] may say something else.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Relaxed)
    }

    /// The plan that this mapper has connected, if any.
    pub fn plan(&self, osm_id: i64) -> Option<Plan> {
        let record = self.load(osm_id).filter(Record::is_connected)?;
        let since = *self.unreachable();
        Some(Plan {
            email: record.email,
            stop: record.stop,
            is_unreachable: since.is_some_and(|since| since.elapsed() >= PATIENCE),
        })
    }

    fn unreachable(&self) -> MutexGuard<'_, Option<Instant>> {
        self.unreachable_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn reached(&self, is_reached: bool) {
        let mut since = self.unreachable();
        if is_reached {
            if since.take().is_some() {
                self.changes.fetch_add(1, Ordering::Relaxed);
            }
            return;
        }
        // The first time, and once the app should say it.
        if since.get_or_insert_with(Instant::now).elapsed() >= PATIENCE {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Asks a model on the mapper's plan. Every answer counts against that, so save it.
    pub fn ask(&self, osm_id: i64, question: &Value) -> Result<String, Trouble> {
        let question = serde_json::to_vec(question)
            .map_err(|error| Trouble::Never(Why::new("invalid_question", error)))?;
        let mut access = self.access(osm_id, None)?;
        let mut answer = self.openai.respond(&access, &question);
        if matches!(answer, Err(Failure::NoAccess)) {
            access = self.access(osm_id, Some(&access))?;
            answer = self.openai.respond(&access, &question);
        }
        self.reached(!matches!(answer, Err(Failure::Unreachable(_))));
        let stop = match answer {
            Ok(answer) => {
                self.stopped(osm_id, &access, None);
                return Ok(answer);
            }
            Err(Failure::NoAccess) => Stop::Ended,
            Err(Failure::Limit(wait)) => Stop::limit(wait),
            Err(Failure::NotAllowed) => Stop::NotAllowed,
            Err(Failure::Unsupported) => Stop::Unsupported,
            Err(failure) => return Err(failure.into()),
        };
        self.stopped(osm_id, &access, Some(stop));
        Err(Trouble::Waits)
    }

    /// Remembers whether the plan that was asked with this access works. By now, it may be another one.
    fn stopped(&self, osm_id: i64, access: &str, stop: Option<Stop>) {
        let _turn = self.lock();
        let Some(mut record) = self.load(osm_id) else {
            return;
        };
        let is_same = record
            .tokens
            .as_ref()
            .is_some_and(|tokens| tokens.access == access);
        if !is_same || record.stop == stop {
            return;
        }
        if stop == Some(Stop::Ended) {
            record.tokens = None;
        }
        record.stop = stop;
        self.save(osm_id, &record);
    }

    /// The mapper wants to try it again, whatever went wrong before.
    pub fn try_again(&self, osm_id: i64) {
        let _turn = self.lock();
        if let Some(mut record) = self.load(osm_id)
            && record.tokens.is_some()
            && record.stop.take().is_some()
        {
            self.save(osm_id, &record);
        }
    }

    /// Access for a request. It is renewed if it is about to end, or if OpenAI refused it.
    fn access(&self, osm_id: i64, refused: Option<&str>) -> Result<String, Trouble> {
        // Renewing gives a new secret and ends the old one, so only one thread may do it.
        let _turn = self.lock();
        let mut record = self.load(osm_id).ok_or(Trouble::Waits)?;
        let tokens = record.tokens.clone().ok_or(Trouble::Waits)?;
        if refused != Some(tokens.access.as_str()) && tokens.until - now() > MARGIN {
            return Ok(tokens.access);
        }
        let client_id = record.client_id.as_deref().unwrap_or_default();
        let renewed = self.openai.renew(client_id, &tokens.refresh);
        self.reached(!matches!(renewed, Err(Failure::Unreachable(_))));
        match renewed {
            Ok(new) => {
                let access = new.access_token;
                record.tokens = Some(Tokens {
                    access: access.clone(),
                    refresh: new.refresh_token.unwrap_or(tokens.refresh),
                    until: now() + new.expires_in.saturating_mul(1000),
                });
                self.save(osm_id, &record);
                Ok(access)
            }
            Err(Failure::NoAccess) => {
                record.tokens = None;
                record.stop = Some(Stop::Ended);
                self.save(osm_id, &record);
                Err(Trouble::Waits)
            }
            Err(Failure::NoClient) => {
                record.client_id = None;
                record.tokens = None;
                record.stop = Some(Stop::Ended);
                self.save(osm_id, &record);
                Err(Trouble::Waits)
            }
            Err(failure) => Err(failure.into()),
        }
    }
}
