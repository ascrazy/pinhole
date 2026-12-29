//! Works through the jobs of one kind in the background.
//!
//! The database is the queue, so nothing is lost when the service stops.

use std::{future::Future, sync::Arc, time::Duration};

use tokio::{sync::Notify, task::JoinSet, time::sleep};

use crate::{
    app::now,
    remote::{RemoteError, Retry},
    store::{
        Store, Tx,
        jobs::{self, Job, JobKind},
    },
};

/// The longest sleep, in case a wake-up is missed.
const NAP: Duration = Duration::from_secs(60);

pub trait Work: Send + Sync + 'static {
    const KIND: JobKind;
    const AT_ONCE: usize;

    /// Users whose jobs have to wait, for example because their budget is used up.
    fn resting(&self, _: &mut Tx) -> impl Future<Output = sqlx::Result<Vec<String>>> + Send {
        async { Ok(Vec::new()) }
    }

    /// Does one job and marks it as succeeded. Stopping in the middle must be safe.
    fn work(&self, job: &Job) -> impl Future<Output = Result<(), Failure>> + Send;
}

/// Why a job was not done.
pub enum Failure {
    Remote(RemoteError),
    /// Nothing went wrong, but the job has to wait: at least this long, and for as long as the work
    /// does not let it start.
    NotYet(Duration),
    /// Our own trouble. The job starts over after a while.
    Internal(anyhow::Error),
}

impl From<RemoteError> for Failure {
    fn from(error: RemoteError) -> Self {
        Self::Remote(error)
    }
}

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self::Internal(error)
    }
}

pub struct Queue<W> {
    pub store: Arc<Store>,
    pub work: W,
    /// Signalled when there is a new job.
    pub wake: Arc<Notify>,
    /// How long to wait after each failure. After the last one, the job fails.
    pub pauses: Vec<Duration>,
    /// How long to wait after a refusal that is no failure. See [`Retry::Wait`].
    pub rest: Duration,
}

pub fn pauses() -> Vec<Duration> {
    [30, 2 * 60, 10 * 60, 30 * 60, 2 * 60 * 60, 6 * 60 * 60]
        .map(Duration::from_secs)
        .to_vec()
}

pub const REST: Duration = Duration::from_secs(5 * 60);

pub fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

impl<W: Work> Queue<W> {
    /// Runs until it is dropped. Dropping it in the middle of a job is safe.
    pub async fn run(self) {
        let queue = Arc::new(self);
        let mut loops = JoinSet::new();
        for _ in 0..W::AT_ONCE {
            let queue = Arc::clone(&queue);
            loops.spawn(async move { queue.work().await });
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
        let resting = self.work.resting(&mut tx).await?;
        let Some(job) = jobs::claim(&mut tx, W::KIND, &resting, time).await? else {
            let due = jobs::next_due(&mut tx, W::KIND, &resting).await?;
            let wait = due.map_or(NAP, |due| {
                Duration::from_millis(u64::try_from(due - time).unwrap_or(0))
            });
            return Ok(Some(wait.min(NAP)));
        };
        tx.commit().await?;
        match self.work.work(&job).await {
            // The work may have queued the next step.
            Ok(()) => self.wake.notify_waiters(),
            Err(failure) => {
                // While a service is down, the other jobs would only fail as well.
                let pause = self.fail(&job, failure).await?;
                sleep(pause).await;
            }
        }
        Ok(None)
    }

    /// Returns how long to leave the service alone.
    async fn fail(&self, job: &Job, failure: Failure) -> sqlx::Result<Duration> {
        let error = match failure {
            Failure::Remote(error) => error,
            Failure::NotYet(wait) => {
                let mut tx = self.store.write().await?;
                jobs::put_back(&mut tx, &job.id, now() + millis(wait)).await?;
                tx.commit().await?;
                return Ok(Duration::ZERO);
            }
            Failure::Internal(error) => {
                RemoteError::new("internal", Retry::Later(None), format!("{error:#}"))
            }
        };
        if let Retry::Wait(at_least) = error.retry {
            return self.rest(job, &error, at_least).await;
        }
        let attempt = usize::try_from(job.attempts).unwrap_or(1).max(1);
        let pause = self.pauses.get(attempt - 1).copied();
        let down = matches!(error.retry, Retry::Later(_));
        let next = match error.retry {
            Retry::Never => None,
            Retry::Once if attempt > 1 => None,
            Retry::Once => pause,
            Retry::Later(at_least) | Retry::Wait(at_least) => {
                pause.map(|pause| pause.max(at_least.unwrap_or_default()))
            }
        };
        tracing::warn!(
            kind = W::KIND.as_str(),
            ticket = job.ticket_id,
            code = error.code,
            attempt,
            retry_in = ?next,
            detail = error.detail,
            "a job failed"
        );
        let (mut tx, time) = (self.store.write().await?, now());
        let due = next.map(|pause| time + millis(pause));
        jobs::retry_or_fail(&mut tx, &job.id, due, error.code, &error.detail, time).await?;
        tx.commit().await?;
        Ok(next.filter(|_| down).unwrap_or_default().min(NAP))
    }

    /// Puts a job back that the service did not want now, without counting an attempt.
    async fn rest(
        &self,
        job: &Job,
        error: &RemoteError,
        at_least: Option<Duration>,
    ) -> sqlx::Result<Duration> {
        let pause = self.rest.max(at_least.unwrap_or_default());
        tracing::warn!(
            kind = W::KIND.as_str(),
            ticket = job.ticket_id,
            code = error.code,
            retry_in = ?pause,
            detail = error.detail,
            "a job has to wait"
        );
        let mut tx = self.store.write().await?;
        let due = now() + millis(pause);
        jobs::rest(&mut tx, &job.id, due, error.code, &error.detail).await?;
        tx.commit().await?;
        // Every other job would be refused as well.
        Ok(pause)
    }
}
