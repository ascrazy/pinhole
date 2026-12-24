//! Reads the photos of new tickets in the background.
//!
//! The database is the queue, so nothing is lost when the service stops.

use std::{sync::Arc, time::Duration};

use osm_companion_api::TicketState;
use serde_json::json;
use tokio::{sync::Notify, task::JoinSet, time::sleep};

use crate::{
    app::{new_id, now},
    images,
    store::{
        Store,
        jobs::{self, Job, JobKind},
        photos::{self, Size},
        readings,
        tickets::{self, Actor},
    },
    vision::{Retry, Vision, VisionError},
};

const AT_ONCE: usize = 3;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest sleep, in case a wake-up is missed.
const NAP: Duration = Duration::from_secs(60);

pub struct Reader {
    pub store: Arc<Store>,
    pub vision: Vision,
    /// Signalled when there is a new job.
    pub wake: Arc<Notify>,
    pub max_per_day: u32,
    /// How long to wait after each failure. After the last one, the job fails.
    pub pauses: Vec<Duration>,
}

pub fn pauses() -> Vec<Duration> {
    [30, 2 * 60, 10 * 60, 30 * 60, 2 * 60 * 60, 6 * 60 * 60]
        .map(Duration::from_secs)
        .to_vec()
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// Why a photo was not read.
enum Failure {
    Vision(VisionError),
    /// Our own trouble. The job starts over after a while.
    Internal(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self::Internal(error.into())
    }
}

impl Reader {
    /// Runs until it is dropped. Dropping it in the middle of a reading is safe.
    pub async fn run(self) {
        let reader = Arc::new(self);
        let mut loops = JoinSet::new();
        for _ in 0..AT_ONCE {
            let reader = Arc::clone(&reader);
            loops.spawn(async move { reader.work().await });
        }
        loops.join_all().await;
    }

    async fn work(&self) {
        loop {
            // Listen before looking, so that a job added in between is not missed.
            let woken = self.wake.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            let wait = match self.next().await {
                Ok(None) => continue,
                Ok(Some(wait)) => wait,
                Err(error) => {
                    tracing::error!(%error, "cannot work on the queue");
                    NAP
                }
            };
            tokio::select! {
                () = woken => {}
                () = sleep(wait) => {}
            }
        }
    }

    /// Does one job, or says how long to wait for the next.
    async fn next(&self) -> sqlx::Result<Option<Duration>> {
        let mut tx = self.store.write().await?;
        let time = now();
        // Jobs that just started may not have their reading yet, so count them too.
        let used = readings::count_since(&mut tx, time - millis(DAY)).await?
            + jobs::running(&mut tx, JobKind::ReadPhotos).await?;
        if used >= self.max_per_day {
            tracing::warn!("the daily limit of readings is reached");
            return Ok(Some(NAP * 10));
        }
        let Some(job) = jobs::claim(&mut tx, JobKind::ReadPhotos, time).await? else {
            let due = jobs::next_due(&mut tx, JobKind::ReadPhotos).await?;
            let wait = due.map_or(NAP, |due| {
                Duration::from_millis(u64::try_from(due - time).unwrap_or(0))
            });
            return Ok(Some(wait.min(NAP)));
        };
        tx.commit().await?;
        match self.read(&job).await {
            Ok(()) => self.finish(&job).await?,
            Err(failure) => self.fail(&job, failure).await?,
        }
        Ok(None)
    }

    async fn read(&self, job: &Job) -> Result<(), Failure> {
        let unread = {
            let mut tx = self.store.read().await?;
            photos::unread(&mut tx, &job.ticket_id).await?
        };
        for photo_id in unread {
            self.read_photo(job, &photo_id).await?;
        }
        Ok(())
    }

    async fn read_photo(&self, job: &Job, photo_id: &str) -> Result<(), Failure> {
        let original = {
            let mut tx = self.store.read().await?;
            photos::image(&mut tx, photo_id, Size::Original).await?
        };
        let Some(original) = original.and_then(|image| image.bytes) else {
            return Err(Failure::Vision(VisionError {
                code: "photo_purged",
                retry: Retry::Never,
                detail: "the image was deleted".into(),
            }));
        };
        let sent = tokio::task::spawn_blocking(move || images::for_model(&original)).await??;

        let reading_id = new_id();
        let mut tx = self.store.write().await?;
        readings::start(
            &mut tx,
            &reading_id,
            photo_id,
            self.vision.model(),
            &sent,
            now(),
        )
        .await?;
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
        facts
            .map(|_| ())
            .map_err(|error| Failure::Vision(error.clone()))
    }

    async fn finish(&self, job: &Job) -> sqlx::Result<()> {
        let (mut tx, time) = (self.store.write().await?, now());
        if !jobs::succeed(&mut tx, &job.id, time).await? {
            return tx.commit().await;
        }
        if let Some(ticket) = tickets::get(&mut tx, &job.ticket_id).await? {
            // Without a location there is nowhere to search.
            let state = if ticket.lat.is_some() {
                jobs::enqueue(
                    &mut tx,
                    &new_id(),
                    &ticket.id,
                    JobKind::FindPlace,
                    &json!({}),
                    time,
                )
                .await?;
                TicketState::Working
            } else {
                TicketState::NeedsChoice
            };
            tickets::set_state(&mut tx, &ticket.id, state, time).await?;
            tickets::add_event(
                &mut tx,
                &ticket.id,
                Actor::Worker,
                "photos_read",
                &json!({}),
                time,
            )
            .await?;
        }
        tx.commit().await
    }

    async fn fail(&self, job: &Job, failure: Failure) -> sqlx::Result<()> {
        let error = match failure {
            Failure::Vision(error) => error,
            Failure::Internal(error) => VisionError {
                code: "internal",
                retry: Retry::Later(None),
                detail: format!("{error:#}"),
            },
        };
        let attempt = usize::try_from(job.attempts).unwrap_or(1).max(1);
        let pause = self.pauses.get(attempt - 1).copied();
        let next = match error.retry {
            Retry::Never => None,
            Retry::Once if attempt > 1 => None,
            Retry::Once => pause,
            Retry::Later(at_least) => pause.map(|pause| pause.max(at_least.unwrap_or_default())),
        };
        tracing::warn!(
            ticket = job.ticket_id,
            code = error.code,
            attempt,
            retry_in = ?next,
            detail = error.detail,
            "could not read a photo"
        );
        let (mut tx, time) = (self.store.write().await?, now());
        let next = next.map(|pause| time + millis(pause));
        jobs::retry_or_fail(&mut tx, &job.id, next, error.code, &error.detail, time).await?;
        tx.commit().await
    }
}
