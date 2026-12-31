//! The mapper's own ChatGPT plan: what the phone knows about it, and access to it.
//!
//! All of it stays on this phone, in the system's safe place for secrets. Our server never gets a token,
//! and hears neither whose plan it is nor why it does not work. A phone has one plan, whoever is connected to
//! OpenStreetMap.

mod openai;
pub mod sign_in;

use std::{
    io,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use pinhole_core::identity::{self, Expected, Identity};
use rune::credentials::Credentials;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    provider::{Trouble, Why},
    server, session,
};
use openai::{Failure, OpenAi};
use sign_in::{Attempt, Known, Problem, Return};
use uuid::Uuid;

const SERVICE: &str = "me.ascrazy.pinhole.chatgpt";
/// Under this name, there is the ID of this installation for OpenAI. It is made up, says nothing about the
/// phone, and is another one than our server knows.
const HOST: &str = "host";
/// Under this name, there is the plan. Before phones had one library for everyone, it was the name of the folder of
/// whoever had connected it.
const PLAN: &str = "phone";
/// How long to wait before asking OpenAI again to end a sign-in.
const REVOKE_PAUSES: [u64; 3] = [0, 2, 10];
/// Where the mapper sees how much of the plan is used, and can set a limit for this app.
pub const USAGE_PAGE: &str = "https://chatgpt.com/settings/usage";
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
    /// Whose it is, as their address and as OpenAI's ID for them.
    pub email: String,
    pub account_id: String,
    pub stop: Option<Stop>,
    /// Whether this phone has not reached OpenAI for a while.
    pub is_unreachable: bool,
}

/// For pictures of the app without a phone: with `PINHOLE_BROWSER=none`, it plays the browser itself, which
/// allows everything. That only works with the stand-in for OpenAI.
pub fn is_browsed_alone(page: &str) -> bool {
    if ASKS_OPENAI || std::env::var_os("PINHOLE_BROWSER").is_none_or(|browser| browser != "none") {
        return false;
    }
    let page = format!("{page}&allow=yes");
    thread::spawn(move || drop(ureq::get(page).call()));
    true
}

/// Everything about it that the app shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub plan: Option<Plan>,
    /// Whether the app waits for the browser.
    pub is_connecting: bool,
    /// Why the last sign-in did not work.
    pub problem: Option<Problem>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Tokens {
    access: String,
    refresh: String,
    until: i64,
}

/// What is saved about the plan.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    /// The registration of this app with their ChatGPT account. OpenAI wants to see the same one again.
    client_id: Option<String>,
    /// Who they are for OpenAI. None if a sign-in was cut off before that was clear.
    subject: Option<String>,
    email: Option<String>,
    /// None if they have to sign in again.
    tokens: Option<Tokens>,
    stop: Option<Stop>,
    /// Whether they did not allow the plan the last time.
    #[serde(default)]
    without_plan: bool,
}

impl Record {
    /// Whether the mapper wants this plan to be used, even if it cannot be used right now.
    fn is_connected(&self) -> bool {
        self.tokens.is_some() || self.stop == Some(Stop::Ended)
    }
}

/// There is only one, so that two threads never renew the same access.
pub struct ChatGpt {
    openai: OpenAi,
    credentials: Credentials,
    turn: Mutex<()>,
    /// Goes up whenever there is something new to show.
    changes: AtomicU64,
    unreachable_since: Mutex<Option<Instant>>,
    signing_in: Mutex<SigningIn>,
}

#[derive(Default)]
struct SigningIn {
    attempt: Option<Arc<Attempt>>,
    /// Why the last one did not work.
    problem: Option<Problem>,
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
            signing_in: Mutex::default(),
        }
    }

    /// For the app as it was built.
    pub fn of_this_app(credentials: Credentials) -> Self {
        let stand_in = format!("{}/openai", server::stand_in());
        Self::new((!ASKS_OPENAI).then_some(stand_in.as_str()), credentials)
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn load(&self) -> Option<Record> {
        self.load_from(PLAN)
    }

    fn load_from(&self, account: &str) -> Option<Record> {
        let found = self.credentials.read_account(SERVICE, account);
        serde_json::from_slice(found.ok()??.secret()).ok()
    }

    /// Best effort. If it fails, the mapper has to sign in again some day.
    fn save(&self, record: &Record) {
        if let Ok(secret) = serde_json::to_vec(record) {
            #[expect(clippy::let_underscore_must_use, reason = "see above")]
            let _ = self.credentials.write_account(SERVICE, PLAN, &secret);
        }
        self.changes.fetch_add(1, Ordering::Relaxed);
    }

    /// Goes up whenever [`Self::plan`] may say something else.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Relaxed)
    }

    /// The plan that is connected, if any.
    pub fn plan(&self) -> Option<Plan> {
        let record = self.load().filter(Record::is_connected)?;
        let since = *self.unreachable();
        Some(Plan {
            email: record.email.unwrap_or_default(),
            account_id: record.subject.unwrap_or_default(),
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
    pub fn ask(&self, question: &Value) -> Result<String, Trouble> {
        let question = serde_json::to_vec(question)
            .map_err(|error| Trouble::Never(Why::new("invalid_question", error)))?;
        let mut access = self.access(None)?;
        let mut answer = self.openai.respond(&access, &question);
        if matches!(answer, Err(Failure::NoAccess)) {
            access = self.access(Some(&access))?;
            answer = self.openai.respond(&access, &question);
        }
        self.reached(!matches!(answer, Err(Failure::Unreachable(_))));
        let stop = match answer {
            Ok(answer) => {
                self.stopped(&access, None);
                return Ok(answer);
            }
            Err(Failure::NoAccess) => Stop::Ended,
            Err(Failure::Limit(wait)) => Stop::limit(wait),
            Err(Failure::NotAllowed) => Stop::NotAllowed,
            Err(Failure::Unsupported) => Stop::Unsupported,
            Err(failure) => return Err(failure.into()),
        };
        self.stopped(&access, Some(stop));
        Err(Trouble::Waits)
    }

    /// Remembers whether the plan that was asked with this access works. By now, it may be another one.
    fn stopped(&self, access: &str, stop: Option<Stop>) {
        let _turn = self.lock();
        let Some(mut record) = self.load() else {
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
        self.save(&record);
    }

    /// The mapper wants to try it again, whatever went wrong before.
    pub fn try_again(&self) {
        let _turn = self.lock();
        if let Some(mut record) = self.load()
            && record.tokens.is_some()
            && record.stop.take().is_some()
        {
            self.save(&record);
        }
    }

    /// Access for a request. It is renewed if it is about to end, or if OpenAI refused it.
    fn access(&self, refused: Option<&str>) -> Result<String, Trouble> {
        // Renewing gives a new secret and ends the old one, so only one thread may do it.
        let _turn = self.lock();
        let mut record = self.load().ok_or(Trouble::Waits)?;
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
                self.save(&record);
                Ok(access)
            }
            Err(Failure::NoAccess) => {
                record.tokens = None;
                record.stop = Some(Stop::Ended);
                self.save(&record);
                Err(Trouble::Waits)
            }
            Err(Failure::NoClient) => {
                record.client_id = None;
                record.tokens = None;
                record.stop = Some(Stop::Ended);
                self.save(&record);
                Err(Trouble::Waits)
            }
            Err(failure) => Err(failure.into()),
        }
    }

    fn signing_in(&self) -> MutexGuard<'_, SigningIn> {
        self.signing_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn view(&self) -> View {
        let plan = self.plan();
        let signing_in = self.signing_in();
        View {
            plan,
            // It is there until it is clear how it ended.
            is_connecting: signing_in.attempt.is_some(),
            problem: signing_in.problem,
        }
    }

    pub fn is_connecting(&self) -> bool {
        self.signing_in().attempt.is_some()
    }

    fn host(&self) -> String {
        let known = self.credentials.read_account(SERVICE, HOST).ok().flatten();
        let known = known.and_then(|known| String::from_utf8(known.secret().to_vec()).ok());
        known.unwrap_or_else(|| {
            let new = Uuid::new_v4().to_string();
            #[expect(
                clippy::let_underscore_must_use,
                reason = "then there is another one next time"
            )]
            let _ = self
                .credentials
                .write_account(SERVICE, HOST, new.as_bytes());
            new
        })
    }

    /// Starts to connect a plan, and returns the page to open in the browser. With
    /// `another`, they want to use another ChatGPT account than before.
    pub fn connect(self: &Arc<Self>, another: bool) -> io::Result<String> {
        self.give_up();
        let known = self.load().filter(|_| !another).and_then(|record| {
            Some(Known {
                client_id: record.client_id?,
                subject: record.subject,
                asks_again: record.without_plan,
            })
        });
        let attempt = Arc::new(Attempt::new(known)?);
        let page = attempt.page(self.openai.auth(), &self.host());
        *self.signing_in() = SigningIn {
            attempt: Some(Arc::clone(&attempt)),
            problem: None,
        };
        self.changes.fetch_add(1, Ordering::Relaxed);
        let own = Arc::clone(self);
        thread::spawn(move || {
            let result = attempt.wait(|back| own.finish(&attempt, back));
            let mut signing_in = own.signing_in();
            let is_newest = |newest: &Arc<Attempt>| Arc::ptr_eq(newest, &attempt);
            if signing_in.attempt.as_ref().is_some_and(is_newest) {
                signing_in.attempt = None;
                signing_in.problem = result.and_then(Result::err);
            }
            drop(signing_in);
            own.changes.fetch_add(1, Ordering::Relaxed);
        });
        Ok(page)
    }

    /// The mapper does not want to sign in after all.
    pub fn give_up(&self) {
        let mut signing_in = self.signing_in();
        if let Some(attempt) = signing_in.attempt.take() {
            attempt.end();
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
        signing_in.problem = None;
    }

    /// The browser is back.
    fn finish(&self, attempt: &Attempt, back: Return) -> Result<(), Problem> {
        let known = attempt.known.as_ref();
        let before = known.map(|known| known.client_id.clone());
        let named = back.client_id.filter(|client| !client.is_empty());
        let client_id = match (before, named) {
            (Some(before), Some(named)) if before != named => return Err(Problem::Failed),
            (Some(before), _) => before,
            (None, named) => named.ok_or(Problem::Failed)?,
        };
        let result = self.exchange(attempt, &client_id, &back.code);
        let _turn = self.lock();
        // They gave up while OpenAI was asked.
        if attempt.is_over() {
            return Err(Problem::Failed);
        }
        let (identity, tokens) = match result {
            Ok(found) => found,
            Err(problem) => {
                // The next sign-in has to use the new registration.
                if self.load().is_none() {
                    let record = Record {
                        client_id: Some(client_id),
                        subject: None,
                        email: None,
                        tokens: None,
                        stop: None,
                        without_plan: false,
                    };
                    self.save(&record);
                }
                return Err(problem);
            }
        };
        let is_same = |known: &Known| {
            known
                .subject
                .as_ref()
                .is_none_or(|s| *s == identity.subject)
        };
        if !known.is_none_or(is_same) {
            return Err(Problem::OtherAccount);
        }
        let without_plan = tokens.is_none();
        let record = Record {
            client_id: Some(client_id),
            subject: Some(identity.subject),
            email: identity
                .email
                .or_else(|| Some("your ChatGPT account".into())),
            tokens,
            stop: None,
            without_plan,
        };
        self.save(&record);
        if without_plan {
            Err(Problem::WithoutPlan)
        } else {
            Ok(())
        }
    }

    /// Whose access it is, and the access if it is for their plan.
    fn exchange(
        &self,
        attempt: &Attempt,
        client_id: &str,
        code: &str,
    ) -> Result<(Identity, Option<Tokens>), Problem> {
        let why = |failure| match failure {
            Failure::Unreachable(_) => Problem::Unreachable,
            _ => Problem::Failed,
        };
        let (verifier, redirect) = (&attempt.verifier, &attempt.redirect);
        let new = self
            .openai
            .exchange(client_id, code, verifier, redirect)
            .map_err(why)?;
        let expected = Expected {
            issuer: self.openai.auth(),
            client_id,
            nonce: &attempt.nonce,
            now: now() / 1000,
        };
        let keys = self.openai.keys().map_err(why)?;
        let identity = identity::verify(&new.id_token, &keys, &expected).ok_or(Problem::Failed)?;
        let has_plan = new.scope.split(' ').any(|scope| scope == sign_in::PLAN);
        let tokens = new
            .refresh_token
            .filter(|_| has_plan)
            .map(|refresh| Tokens {
                access: new.access_token,
                refresh,
                until: now() + new.expires_in.saturating_mul(1000),
            });
        Ok((identity, tokens))
    }

    /// Takes over the plan from when each mapper on this phone had one. `ids` are their numbers, and the first one
    /// whose plan can be used keeps it. All others are ended. It can be stopped at any moment and repeated.
    ///
    /// Returns whether everything is in its place.
    pub fn adopt(self: &Arc<Self>, ids: &[i64]) -> bool {
        let _turn = self.lock();
        let old = ids.iter().filter_map(|id| {
            let account = session::folder(*id);
            Some((self.load_from(&account)?, account))
        });
        let old: Vec<_> = old.collect();
        if old.is_empty() {
            return true;
        }
        let all = self.load().into_iter();
        let all: Vec<_> = all
            .chain(old.iter().map(|(record, _)| record.clone()))
            .collect();
        // Next to a plan that works, one that needs a new sign-in is worth more than only a registration.
        let is_usable = |record: &&Record| record.tokens.is_some();
        let is_connected = |record: &&Record| record.is_connected();
        let best = all.iter().find(is_usable);
        let best = best.or_else(|| all.iter().find(is_connected));
        let Some(best) = best.or(all.first()) else {
            return true;
        };
        self.save(best);
        let secret = |record: &Record| record.tokens.as_ref().map(|it| it.refresh.clone());
        // Nothing may go before it is known to be there.
        if self.load().as_ref().map(secret) != Some(secret(best)) {
            return false;
        }
        for (record, account) in &old {
            #[expect(clippy::let_underscore_must_use, reason = "it is only there twice")]
            let _ = self.credentials.delete_account(SERVICE, account);
            if let Some(tokens) = record
                .tokens
                .clone()
                .filter(|_| secret(record) != secret(best))
            {
                let client_id = record.client_id.clone().unwrap_or_default();
                self.revoke(client_id, tokens, |_| {});
            }
        }
        true
    }

    /// Stops using the mapper's plan at once. Then it asks OpenAI to end the sign-in, and tells whether that
    /// was confirmed. The registration stays, because OpenAI wants to see the same one again.
    pub fn disconnect(self: &Arc<Self>, tell: impl FnOnce(bool) + Send + 'static) {
        self.give_up();
        let _turn = self.lock();
        let Some(mut record) = self.load() else {
            return;
        };
        let client_id = record.client_id.clone().unwrap_or_default();
        let tokens = record.tokens.take();
        record.stop = None;
        self.save(&record);
        if let Some(tokens) = tokens {
            self.revoke(client_id, tokens, tell);
        }
    }

    fn revoke(
        self: &Arc<Self>,
        client_id: String,
        tokens: Tokens,
        tell: impl FnOnce(bool) + Send + 'static,
    ) {
        let own = Arc::clone(self);
        thread::spawn(move || {
            let is_done = REVOKE_PAUSES.iter().any(|pause| {
                thread::sleep(Duration::from_secs(*pause));
                own.openai.revoke(&client_id, &tokens.refresh)
            });
            tell(is_done);
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A phone with what older apps have saved, as whoever has this number.
    fn phone(all: &[(i64, Option<&str>, Option<Stop>)]) -> (Credentials, Arc<ChatGpt>) {
        let credentials = Credentials::memory();
        for (id, refresh, stop) in all {
            let record = Record {
                client_id: Some(format!("client-{id}")),
                subject: Some(format!("subject-{id}")),
                email: Some(format!("{id}@example.org")),
                tokens: refresh.map(|refresh| Tokens {
                    access: "a".into(),
                    refresh: refresh.into(),
                    until: 5,
                }),
                stop: *stop,
                without_plan: false,
            };
            let secret = serde_json::to_vec(&record).unwrap();
            let account = session::folder(*id);
            credentials
                .write_account(SERVICE, &account, &secret)
                .unwrap();
        }
        // Nobody is there, so nothing is ended for real.
        let chatgpt = ChatGpt::new(Some("http://127.0.0.1:9"), credentials.clone());
        (credentials, Arc::new(chatgpt))
    }

    fn account(chatgpt: &ChatGpt) -> Option<String> {
        Some(chatgpt.plan()?.account_id)
    }

    #[test]
    fn a_plan_from_before_stays_connected() {
        let (credentials, chatgpt) = phone(&[(7, Some("r"), None), (0, None, None)]);
        for _ in 0..2 {
            assert!(chatgpt.adopt(&[7, 0]));
            assert_eq!(account(&chatgpt).as_deref(), Some("subject-7"));
            for old in ["user-7", "user-0"] {
                assert!(credentials.read_account(SERVICE, old).unwrap().is_none());
            }
        }
        // Without any, there is nothing to do.
        let (_, chatgpt) = phone(&[]);
        assert!(chatgpt.adopt(&[7, 0]) && chatgpt.plan().is_none());
    }

    #[test]
    fn of_several_plans_the_first_one_that_works_stays() {
        let ended = Some(Stop::Ended);
        let (_, chatgpt) = phone(&[(7, None, ended), (0, Some("r"), None), (8, Some("s"), None)]);
        assert!(chatgpt.adopt(&[7, 0, 8]));
        assert_eq!(account(&chatgpt).as_deref(), Some("subject-0"));
        // One that needs a new sign-in is still theirs.
        let (_, chatgpt) = phone(&[(0, None, None), (7, None, ended)]);
        assert!(chatgpt.adopt(&[0, 7]));
        assert_eq!(chatgpt.plan().unwrap().stop, ended);
        // Somebody disconnected it, so only the registration stays.
        let (_, chatgpt) = phone(&[(7, None, None)]);
        assert!(chatgpt.adopt(&[7]) && chatgpt.plan().is_none());
        assert_eq!(
            chatgpt.load().unwrap().client_id.as_deref(),
            Some("client-7")
        );
    }

    #[test]
    fn it_can_be_cut_off_after_the_plan_is_in_its_place() {
        let (credentials, chatgpt) = phone(&[(7, Some("r"), None)]);
        let old = credentials
            .read_account(SERVICE, "user-7")
            .unwrap()
            .unwrap();
        assert!(chatgpt.adopt(&[7]));
        credentials
            .write_account(SERVICE, "user-7", old.secret())
            .unwrap();
        assert!(chatgpt.adopt(&[7]));
        assert_eq!(account(&chatgpt).as_deref(), Some("subject-7"));
        assert!(
            credentials
                .read_account(SERVICE, "user-7")
                .unwrap()
                .is_none()
        );
    }
}
