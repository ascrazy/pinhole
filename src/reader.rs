//! Reads the photos of new tickets.

use std::{sync::Arc, time::Duration};

use pinhole_ai::cloudflare::{self, Tokens};
use pinhole_api::{NewFact, TicketState};
use serde_json::{Value, json};

use crate::{
    app::{new_id, now},
    budget::{Budget, Use},
    gateway::Gateway,
    images::{self, ImageError, Turn},
    queue::{Failure, Work, millis},
    remote::{RemoteError, Retry},
    store::{
        Store, Tx,
        budgets::{self, Answer},
        jobs::{self, Job, JobKind},
        photos::{self, Size},
        readings,
        tickets::{self, Actor},
    },
};

/// How long to wait while the same photo is read for someone else.
const ELSEWHERE: Duration = Duration::from_secs(5);
/// No request takes this long.
const LONGEST: Duration = Duration::from_secs(3 * 60);

pub struct Reader {
    pub store: Arc<Store>,
    pub gateway: Gateway,
    pub model: String,
    pub budget: Budget,
}

/// A complete answer. The facts in it may still be unusable.
#[derive(Debug)]
pub struct Reply {
    pub raw: Value,
    pub tokens: Tokens,
    pub facts: Result<Vec<NewFact>, RemoteError>,
}

impl Reply {
    fn new(model: &str, raw: Value) -> Self {
        Self {
            tokens: cloudflare::tokens(Use::ReadPhoto, model, &raw),
            facts: cloudflare::photo_read(model, &raw).map_err(|why| RemoteError::unusable(&why)),
            raw,
        }
    }
}

impl Work for Reader {
    const KIND: JobKind = JobKind::ReadPhotos;
    const AT_ONCE: usize = 3;

    async fn resting(&self, tx: &mut Tx) -> sqlx::Result<Vec<String>> {
        // Only saves work. What counts is the check right before each request.
        budgets::used_up(tx, &self.budget).await
    }

    async fn work(&self, job: &Job) -> Result<(), Failure> {
        let (ticket, unread) = {
            let mut tx = self.store.read().await?;
            let ticket = tickets::get(&mut tx, &job.ticket_id).await?;
            (ticket, photos::unread(&mut tx, &job.ticket_id).await?)
        };
        // From when such photos were still accepted. There is nowhere to search for the place.
        if ticket.is_some_and(|ticket| ticket.location.is_none()) {
            let detail = "the photo has no location";
            return Err(RemoteError::new("no_location", Retry::Never, detail).into());
        }
        for photo_id in unread {
            self.read_photo(job, &photo_id).await?;
        }
        Ok(self.finish(job).await?)
    }
}

impl Reader {
    async fn read_photo(&self, job: &Job, photo_id: &str) -> Result<(), Failure> {
        // Before loading it, so that no more than one is in memory.
        let turn = Turn::wait().await;
        let original = {
            let mut tx = self.store.read().await?;
            photos::image(&mut tx, photo_id, Size::Original).await?
        };
        let Some(original) = original.and_then(|image| image.bytes) else {
            let detail = "the image was deleted";
            return Err(RemoteError::new("photo_purged", Retry::Never, detail).into());
        };
        let (sent, turn) = turn
            .run(move || images::for_model(&original))
            .await
            .map_err(anyhow::Error::from)?;
        // Others can go on while the model reads this one.
        drop(turn);
        let sent = sent.map_err(|error| {
            // Another try would end in the same way.
            let code = match error {
                ImageError::TooLarge => "photo_too_large",
                ImageError::Unsupported | ImageError::Damaged(_) => "photo_damaged",
            };
            RemoteError::new(code, Retry::Never, error)
        })?;

        let reading_id = new_id();
        let (mut tx, time) = (self.store.write().await?, now());
        // Deleted in the meantime, but someone else may still have the photo.
        if tickets::get(&mut tx, &job.ticket_id).await?.is_none() {
            return Ok(());
        }
        let known = readings::known(&mut tx, photo_id, time - millis(LONGEST)).await?;
        if known.read {
            return Ok(());
        }
        if known.running {
            return Err(Failure::NotYet(ELSEWHERE));
        }
        let kind = Use::ReadPhoto;
        let answer = budgets::reserve(&mut tx, &job.ticket_id, &self.budget, kind, time).await?;
        let Answer::Reserved(reserved) = answer else {
            return Err(Failure::NotYet(Duration::ZERO));
        };
        readings::start(&mut tx, &reading_id, photo_id, &self.model, &sent, time).await?;
        tx.commit().await?;

        let started = std::time::Instant::now();
        let question = cloudflare::read_photo(&self.model, &sent.jpeg);
        let path = cloudflare::path(kind, &self.model);
        let answer = self.gateway.post(path, &question).await;
        let ms = started.elapsed().as_millis();
        let reply = answer.map(|raw| Reply::new(&self.model, raw));
        let cost = match &reply {
            Ok(reply) => self.budget.cost(kind, reply.tokens),
            Err(error) => self.budget.cost_of_failure(kind, error),
        };
        let mut tx = self.store.write().await?;
        budgets::settle(&mut tx, reserved, cost).await?;
        let (reply, facts) = match &reply {
            Ok(reply) => (Some(reply), reply.facts.as_ref()),
            Err(error) => (None, Err(error)),
        };
        let code = facts.err().map(|error| error.code);
        readings::finish(&mut tx, &reading_id, reply, code, now()).await?;
        for fact in facts.into_iter().flatten() {
            readings::add_fact(&mut tx, &new_id(), &reading_id, fact).await?;
        }
        tx.commit().await?;
        // No names, numbers or places in the log.
        tracing::info!(
            ticket = job.ticket_id,
            ms,
            input = reply.and_then(|reply| reply.tokens.input),
            output = reply.and_then(|reply| reply.tokens.output),
            cost,
            facts = facts.map(Vec::len).unwrap_or_default(),
            error = code,
            "read a photo"
        );
        facts.map(|_| ()).map_err(|error| error.clone().into())
    }

    async fn finish(&self, job: &Job) -> sqlx::Result<()> {
        let (mut tx, time) = (self.store.write().await?, now());
        if !jobs::succeed(&mut tx, &job.id, time).await? {
            return tx.commit().await;
        }
        if let Some(ticket) = tickets::get(&mut tx, &job.ticket_id).await? {
            let kind = JobKind::FindPlace;
            jobs::enqueue(&mut tx, &new_id(), &ticket.id, kind, &json!({}), time).await?;
            tickets::set_state(&mut tx, &ticket.id, TicketState::Working, time).await?;
            let event = "photos_read";
            tickets::add_event(&mut tx, &ticket.id, Actor::Worker, event, &json!({}), time).await?;
        }
        tx.commit().await
    }
}
