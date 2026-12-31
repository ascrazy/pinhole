//! The Pinhole provider: passes what a phone asks on to the AI gateway, and charges its budget.
//!
//! A question has an ID that the phone makes, and there is one answer for each. It is kept until the phone
//! has made something of it. So nothing is paid twice if the phone is cut off, and asks again.

use std::{sync::Arc, time::Duration};

use pinhole_ai::cloudflare::{self, Tokens};
use pinhole_api::Models;
use serde_json::Value;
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
    form,
    gateway::Gateway,
    remote::{RemoteError, Retry},
    store::{
        Store, Tx,
        budgets::{self, Reserved},
        questions,
    },
};

/// How many questions with photos may be in memory.
const PHOTOS: usize = 6;

/// Why there is no answer.
#[derive(Debug, Clone)]
pub enum Refusal {
    Gateway(RemoteError),
    /// The phone's other questions hold the rest of their budget.
    Busy,
    UsedUp,
    /// All phones together have spent what they may today.
    NotToday,
    /// This server has no gateway.
    NoGateway,
    Internal,
}

pub type Outcome = Result<Arc<str>, Refusal>;

/// Which question it is, and who pays for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub device_id: i64,
    pub id: String,
    /// How many photos of this phone were read and still need their place, for which the budget is kept.
    pub waiting: u32,
}

impl Question {
    fn key(&self) -> String {
        format!("{}/{}", self.device_id, self.id)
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
    /// By [`Question::key`].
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

    /// Waits until there is memory for a question.
    pub async fn room(&self, kind: Use) -> Option<OwnedSemaphorePermit> {
        match kind {
            Use::ReadPhoto => Arc::clone(&self.room).acquire_owned().await.ok(),
            Use::FindPlace => None,
        }
    }

    pub fn running(&self, question: &Question) -> Option<Flight<Outcome>> {
        self.flights.get(&question.key())
    }

    /// What to ask the gateway instead of the phone's own bytes. If we don't want to pay for it, says why.
    /// Takes the question, so that the memory for it is free again.
    #[expect(clippy::needless_pass_by_value, reason = "it is not needed any more")]
    pub fn check(&self, kind: Use, question: Vec<u8>) -> Result<Vec<u8>, &'static str> {
        form::checked(&self.models, kind, &question)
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
        questions::get(tx, self.which.device_id, &self.which.id).await
    }

    async fn reserve(&self, tx: &mut Tx) -> sqlx::Result<Reserved> {
        let (device_id, budget) = (self.which.device_id, &self.budget);
        let balance = budgets::balance(tx, device_id, budget, self.which.waiting.into()).await?;
        budgets::reserve(tx, device_id, &balance, budget, self.kind, now()).await
    }

    async fn keep(&self, tx: &mut Tx, answer: &str, tokens: Tokens) -> sqlx::Result<()> {
        questions::tidy(tx, now() - millis(KEPT)).await?;
        questions::add(
            tx,
            self.which.device_id,
            &self.which.id,
            answer,
            tokens,
            now(),
        )
        .await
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
            Reserved::NotToday => {
                tracing::warn!("all phones together have spent what they may today");
                return Ok(Err(Refusal::NotToday));
            }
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
        budgets::settle(&mut tx, reserved, cost, now()).await?;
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
