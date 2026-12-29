//! Reads the photos of new tickets.

use std::{sync::Arc, time::Duration};

use pinhole_ai::cloudflare::{self, Tokens};
use pinhole_api::NewFact;
use serde_json::Value;

use crate::{
    app::{new_id, now},
    budget::{Budget, Use},
    gateway::Gateway,
    images::{self, ImageError, Turn},
    queue::{Failure, Work},
    remote::{RemoteError, Retry},
    store::{
        Store, Tx,
        budgets::{self, Reserved},
        jobs::{Job, JobKind},
        photos::{self, Size},
        readings, tickets,
    },
    work,
};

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
        for (photo_id, _) in unread {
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
        // Deleted in the meantime.
        if tickets::get(&mut tx, &job.ticket_id).await?.is_none() {
            return Ok(());
        }
        let kind = Use::ReadPhoto;
        let answer = budgets::reserve(&mut tx, &job.id, &self.budget, kind, time).await?;
        let Reserved::Yes(reserved) = answer else {
            return Err(Failure::NotYet(Duration::ZERO));
        };
        readings::start(&mut tx, &reading_id, photo_id, &self.model, &sent, time).await?;
        tx.commit().await?;

        let started = std::time::Instant::now();
        let question = cloudflare::read_photo(&self.model, &sent.jpeg);
        let path = cloudflare::path(kind, &self.model);
        let answer = self.gateway.post(path, question.to_string().into()).await;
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
        if code.is_none() {
            readings::use_for(&mut tx, &reading_id, &job.ticket_id, photo_id).await?;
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
        let mut tx = self.store.write().await?;
        work::photos_read(&mut tx, &job.id, &job.ticket_id, now()).await?;
        tx.commit().await
    }
}
