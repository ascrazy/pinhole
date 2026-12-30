//! The Pinhole provider: passes what a phone asks on to the AI gateway, and charges the mapper's budget.
//!
//! A question has an ID that the phone makes, and there is one answer for each. It is kept until the phone
//! has made something of it. So nothing is paid twice if the phone is cut off, and asks again. Questions of
//! older apps belong to a task of the server instead.

use std::{sync::Arc, time::Duration};

use pinhole_ai::cloudflare::{self, MAX_REQUEST_BYTES, Tokens};
use pinhole_api::Models;
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::sleep,
};

use crate::{
    activity::Activity,
    app::{millis, now},
    budget::{Budget, Use},
    config::Config,
    flights::{Flight, Flights},
    gateway::Gateway,
    remote::{RemoteError, Retry},
    store::{
        Store, Tx, answers,
        budgets::{self, Reserved},
        questions,
    },
};

/// How many questions with photos may be in memory.
const PHOTOS: usize = 6;
/// The longest question about a place. 120 places and all kinds of businesses have about 40 KB.
const MAX_PLACES: usize = 256 * 1024;
/// The longest question about a photo, without the photo.
const MAX_WORDS: usize = 32 * 1024;

/// Why there is no answer.
#[derive(Debug, Clone)]
pub enum Refusal {
    Gateway(RemoteError),
    /// The mapper's other questions hold the rest of their budget.
    Busy,
    UsedUp,
    /// This server has no gateway.
    NoGateway,
    Internal,
}

pub type Outcome = Result<Arc<str>, Refusal>;

/// Which question it is, and who pays for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// A task that the server handed out.
    Task(String),
    Own {
        osm_id: i64,
        id: String,
        /// How many photos of this mapper were read and still need their place, for which the budget is kept.
        waiting: u32,
    },
}

impl Question {
    fn key(&self) -> String {
        match self {
            Self::Task(id) => id.clone(),
            Self::Own { osm_id, id, .. } => format!("{osm_id}/{id}"),
        }
    }
}

/// How long an answer is kept that no phone deletes.
const KEPT: Duration = Duration::from_secs(14 * 24 * 60 * 60);

pub struct Relay {
    store: Arc<Store>,
    /// Counts what runs, so that the service does not stop in the middle.
    activity: Arc<Activity>,
    gateway: Option<Gateway>,
    pub budget: Budget,
    pub models: Models,
    /// By task.
    flights: Arc<Flights<Outcome>>,
    room: Arc<Semaphore>,
}

impl Relay {
    pub fn new(
        store: Arc<Store>,
        activity: Arc<Activity>,
        gateway: Option<Gateway>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            store,
            activity,
            gateway,
            budget: config.budget()?,
            models: Models {
                reads: config.vision_model.clone(),
                finds: config.decision_model.clone(),
            },
            flights: Arc::default(),
            room: Arc::new(Semaphore::new(PHOTOS)),
        })
    }

    /// Without a gateway, there is nothing for phones to do.
    pub fn is_on(&self) -> bool {
        self.gateway.is_some()
    }

    pub fn longest(kind: Use) -> usize {
        match kind {
            Use::ReadPhoto => MAX_REQUEST_BYTES,
            Use::FindPlace => MAX_PLACES,
        }
    }

    /// Waits until there is memory for a question.
    pub async fn room(&self, kind: Use) -> Option<OwnedSemaphorePermit> {
        match kind {
            Use::ReadPhoto => Arc::clone(&self.room).acquire_owned().await.ok(),
            Use::FindPlace => None,
        }
    }

    pub fn running(&self, task: &str) -> Option<Flight<Outcome>> {
        self.flights.get(task)
    }

    pub fn running_question(&self, question: &Question) -> Option<Flight<Outcome>> {
        self.flights.get(&question.key())
    }

    /// Whether this is a question that we want to pay for. If not, says why.
    pub fn check(&self, kind: Use, question: &[u8]) -> Result<(), &'static str> {
        check(&self.models, kind, question)
    }

    /// Asks the gateway, unless that was done already. It goes on when nobody waits for it.
    pub fn ask(
        &self,
        kind: Use,
        which: Question,
        question: Vec<u8>,
        room: Option<OwnedSemaphorePermit>,
    ) -> Flight<Outcome> {
        let running = Arc::clone(&self.activity).keep_awake();
        let asked = Asked {
            store: Arc::clone(&self.store),
            gateway: self.gateway.clone(),
            budget: self.budget,
            model: match kind {
                Use::ReadPhoto => self.models.reads.clone(),
                Use::FindPlace => self.models.finds.clone(),
            },
            kind,
            which,
        };
        let key = asked.which.key();
        self.flights.start(&key, async move {
            let outcome = asked.answer(question).await;
            drop((room, running));
            outcome.unwrap_or_else(|error| {
                tracing::error!(%error, "cannot pass a question on");
                Err(Refusal::Internal)
            })
        })
    }

    /// Returns once nothing is on its way any more.
    pub async fn finish(&self) {
        while !self.flights.is_empty() {
            sleep(Duration::from_millis(100)).await;
        }
    }
}

struct Asked {
    store: Arc<Store>,
    gateway: Option<Gateway>,
    budget: Budget,
    model: String,
    kind: Use,
    which: Question,
}

impl Asked {
    async fn known(&self, tx: &mut Tx) -> sqlx::Result<Option<String>> {
        match &self.which {
            Question::Task(id) => answers::get(tx, id).await,
            Question::Own { osm_id, id, .. } => questions::get(tx, *osm_id, id).await,
        }
    }

    async fn reserve(&self, tx: &mut Tx) -> sqlx::Result<Reserved> {
        let (budget, now) = (&self.budget, now());
        match &self.which {
            Question::Task(id) => budgets::reserve(tx, id, budget, self.kind, now).await,
            Question::Own {
                osm_id, waiting, ..
            } => {
                let searches = i64::from(*waiting);
                let balance = budgets::balance_with(tx, *osm_id, budget, searches).await?;
                budgets::reserve_from(tx, *osm_id, &balance, budget, self.kind, now).await
            }
        }
    }

    async fn keep(&self, tx: &mut Tx, answer: &str, tokens: Tokens) -> sqlx::Result<()> {
        match &self.which {
            Question::Task(id) => answers::add(tx, id, answer, tokens, now()).await,
            Question::Own { osm_id, id, .. } => {
                questions::tidy(tx, now() - millis(KEPT)).await?;
                questions::add(tx, *osm_id, id, answer, tokens, now()).await
            }
        }
    }

    async fn answer(&self, question: Vec<u8>) -> anyhow::Result<Outcome> {
        let Some(gateway) = &self.gateway else {
            return Ok(Err(Refusal::NoGateway));
        };
        let mut tx = self.store.write().await?;
        if let Some(known) = self.known(&mut tx).await? {
            return Ok(Ok(known.into()));
        }
        let reserved = self.reserve(&mut tx).await?;
        tx.commit().await?;
        let reserved = match reserved {
            Reserved::Yes(id) => id,
            Reserved::Later => return Ok(Err(Refusal::Busy)),
            Reserved::UsedUp => return Ok(Err(Refusal::UsedUp)),
        };
        let started = std::time::Instant::now();
        let path = cloudflare::path(self.kind, &self.model);
        let answer = gateway.post(path, question).await;
        let tokens = answer
            .as_ref()
            .map(|raw| cloudflare::tokens(self.kind, &self.model, raw))
            .unwrap_or_default();
        let cost = match &answer {
            Ok(_) => self.budget.cost(self.kind, tokens),
            Err(error) => self.budget.cost_of_failure(self.kind, error),
        };
        let answer = answer.map(|raw: Value| raw.to_string());
        let mut tx = self.store.write().await?;
        budgets::settle(&mut tx, reserved, cost).await?;
        if let Ok(answer) = &answer {
            self.keep(&mut tx, answer, tokens).await?;
        }
        tx.commit().await?;
        // Nothing of the question or the answer in the log.
        tracing::info!(
            question = self.which.key(),
            kind = ?self.kind,
            ms = started.elapsed().as_millis(),
            input = tokens.input,
            output = tokens.output,
            cost,
            error = answer.as_ref().err().map(|error| error.code),
            detail = answer.as_ref().err().map(|error| error.detail.as_str()),
            "asked the AI"
        );
        Ok(match answer {
            Ok(answer) => Ok(answer.into()),
            Err(error) => Err(Refusal::Gateway(error)),
        })
    }
}

impl Refusal {
    /// How long to leave the gateway alone, if it says so.
    pub fn wait(&self) -> Option<Duration> {
        match self {
            Self::Gateway(RemoteError {
                retry: Retry::Later(wait) | Retry::Wait(wait),
                ..
            }) => *wait,
            _ => None,
        }
    }
}

/// The formats that the models take. What is not in here is refused, such as tools, or asking for
/// several answers at once.
#[expect(dead_code, reason = "they only have to be there")]
mod format {
    use super::*;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(super) struct OpenAi<'a> {
        pub(super) model: String,
        pub(super) max_completion_tokens: u32,
        #[serde(borrow)]
        reasoning_effort: Option<&'a RawValue>,
        #[serde(borrow)]
        response_format: Option<&'a RawValue>,
        #[serde(borrow)]
        messages: &'a RawValue,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(super) struct Claude<'a> {
        pub(super) model: String,
        pub(super) max_tokens: u32,
        #[serde(borrow)]
        system: Option<&'a RawValue>,
        #[serde(borrow)]
        output_config: Option<&'a RawValue>,
        #[serde(borrow)]
        messages: &'a RawValue,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(super) struct Jev<'a> {
        pub(super) model: String,
        #[serde(borrow)]
        input: &'a RawValue,
    }
}

fn check(models: &Models, kind: Use, question: &[u8]) -> Result<(), &'static str> {
    const FORM: &str = "not a question for this model";
    if question.len() > Relay::longest(kind) {
        return Err("the question is too long");
    }
    let (wanted, model, longest_answer) = match kind {
        Use::FindPlace => {
            let asked: format::Jev = serde_json::from_slice(question).map_err(|_| FORM)?;
            (&models.finds, asked.model, 0)
        }
        Use::ReadPhoto if cloudflare::is_claude(&models.reads) => {
            let asked: format::Claude = serde_json::from_slice(question).map_err(|_| FORM)?;
            (&models.reads, asked.model, asked.max_tokens)
        }
        Use::ReadPhoto => {
            let asked: format::OpenAi = serde_json::from_slice(question).map_err(|_| FORM)?;
            (&models.reads, asked.model, asked.max_completion_tokens)
        }
    };
    if *wanted != model {
        return Err("this model is not offered");
    }
    if longest_answer > cloudflare::MAX_OUTPUT_TOKENS {
        return Err("the answer could be too long");
    }
    if kind == Use::ReadPhoto && question.len() - photo_length(question) > MAX_WORDS {
        return Err("there is more than one photo in it");
    }
    Ok(())
}

/// How much of a question is its photo: the longest text in quotes. Words cost far more than a photo of
/// the same length.
fn photo_length(question: &[u8]) -> usize {
    let texts = question.split(|byte| *byte == b'"');
    let is_photo = |text: &&[u8]| {
        let text = text
            .strip_prefix(b"data:image/jpeg;base64,")
            .unwrap_or(text);
        // How every JPEG starts.
        text.starts_with(b"/9j/")
    };
    texts.filter(is_photo).map(<[u8]>::len).max().unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_our_own_questions_are_passed_on() {
        let models = |reads: &str| Models {
            reads: reads.into(),
            finds: "typesafe/jev-1.14.0".into(),
        };
        let photo = [&[0xff, 0xd8, 0xff][..], &[7; 100_000]].concat();
        for model in ["meta/muse-ember-1.1", "anthropic/claude-haiku-5.5"] {
            let models = models(model);
            let ask = |question: &Value| {
                check(&models, Use::ReadPhoto, question.to_string().as_bytes()).is_ok()
            };
            let question = cloudflare::read_photo(model, &photo);
            assert!(ask(&question));
            let with = |key: &str, value: Value| {
                let mut other = question.clone();
                other[key] = value;
                ask(&other)
            };
            assert!(!with("model", json!("openai/gpt-6")));
            assert!(!with("tools", json!([])) && !with("n", json!(5)));
            assert!(!with("max_tokens", json!(9000)));
            assert!(!with("max_completion_tokens", json!(9000)));
            let messages = &question["messages"];
            assert!(!with("messages", json!([messages, messages])), "two photos");
            assert!(!with("messages", json!("a word ".repeat(9000))));
            assert!(!ask(&json!({ "model": model })));
        }
        let place = |question: Value| {
            let question = question.to_string();
            check(&models(""), Use::FindPlace, question.as_bytes()).is_ok()
        };
        assert!(place(
            json!({ "model": "typesafe/jev-1.14.0", "input": {} })
        ));
        assert!(!place(
            json!({ "model": "meta/muse-ember-1.1", "input": {} })
        ));
        let long = "a".repeat(MAX_PLACES);
        assert!(!place(
            json!({ "model": "typesafe/jev-1.14.0", "input": long })
        ));
    }
}
