//! Reads the photos of new tickets.

use std::{sync::Arc, time::Duration};

use pinhole_api::TicketState;
use serde_json::json;

use crate::{
    app::{new_id, now},
    images::{self, ImageError, Turn},
    queue::{Failure, Work, millis},
    remote::{RemoteError, Retry},
    store::{
        Store, Tx,
        jobs::{self, Job, JobKind},
        photos::{self, Size},
        readings,
        tickets::{self, Actor},
        usage::{self, Limits, Use},
    },
    vision::Vision,
};

/// How long to wait while the same photo is read for someone else.
const ELSEWHERE: Duration = Duration::from_secs(5);
/// No request takes this long.
const LONGEST: Duration = Duration::from_secs(3 * 60);

pub struct Reader {
    pub store: Arc<Store>,
    pub vision: Vision,
    pub limits: Limits,
}

impl Work for Reader {
    const KIND: JobKind = JobKind::ReadPhotos;
    const AT_ONCE: usize = 3;

    async fn may_start(&self, tx: &mut Tx) -> sqlx::Result<bool> {
        // Only saves work. What counts is the check right before each request.
        let again = usage::again_at(tx, None, Use::ReadPhoto, self.limits, now()).await?;
        Ok(again.is_none())
    }

    async fn resting(&self, tx: &mut Tx) -> sqlx::Result<Vec<String>> {
        let mut resting = Vec::new();
        for (user_id, osm_id) in jobs::users_waiting(tx, JobKind::ReadPhotos).await? {
            let again = usage::again_at(tx, Some(osm_id), Use::ReadPhoto, self.limits, now());
            if again.await?.is_some() {
                resting.push(user_id);
            }
        }
        Ok(resting)
    }

    async fn work(&self, job: &Job) -> Result<(), Failure> {
        let unread = {
            let mut tx = self.store.read().await?;
            photos::unread(&mut tx, &job.ticket_id).await?
        };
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
        if !usage::charge(&mut tx, &job.ticket_id, kind, self.limits, time).await? {
            return Err(Failure::NotYet(Duration::ZERO));
        }
        let model = self.vision.model();
        readings::start(&mut tx, &reading_id, photo_id, model, &sent, time).await?;
        tx.commit().await?;

        let started = std::time::Instant::now();
        let reply = self.vision.read(&sent.jpeg).await;
        let ms = started.elapsed().as_millis();
        let mut tx = self.store.write().await?;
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
            input = reply.and_then(|reply| reply.input_tokens),
            output = reply.and_then(|reply| reply.output_tokens),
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
            // Without a location there is nowhere to search.
            let state = if ticket.location.is_some() {
                let kind = JobKind::FindPlace;
                jobs::enqueue(&mut tx, &new_id(), &ticket.id, kind, &json!({}), time).await?;
                TicketState::Working
            } else {
                TicketState::NeedsChoice
            };
            tickets::set_state(&mut tx, &ticket.id, state, time).await?;
            let event = "photos_read";
            tickets::add_event(&mut tx, &ticket.id, Actor::Worker, event, &json!({}), time).await?;
        }
        tx.commit().await
    }
}
