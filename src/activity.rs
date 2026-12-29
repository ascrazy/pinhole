//! Notices when nobody uses the service and no work is left, so that it can stop until the next
//! request. A host such as Fly.io starts it again then, and costs almost nothing in between.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use tokio::time::sleep;

use crate::store::{Store, sending};

/// The requests of clients that may use the service.
#[derive(Debug)]
pub struct Activity(Mutex<Requests>);

#[derive(Debug)]
struct Requests {
    running: usize,
    last: Instant,
}

impl Default for Activity {
    fn default() -> Self {
        Self(Mutex::new(Requests {
            running: 0,
            last: Instant::now(),
        }))
    }
}

impl Activity {
    /// Counts a request until the result is dropped.
    pub fn request(&self) -> Running<'_> {
        self.lock().running += 1;
        Running(self)
    }

    /// The same for work that goes on after the request.
    pub fn keep_awake(self: Arc<Self>) -> impl Send + Sync + 'static {
        self.lock().running += 1;
        Awake(self)
    }

    fn end(&self) {
        let mut requests = self.lock();
        requests.running -= 1;
        requests.last = Instant::now();
    }

    /// How long ago the last request ended, or zero while one runs.
    fn quiet_for(&self) -> Duration {
        let requests = self.lock();
        if requests.running > 0 {
            return Duration::ZERO;
        }
        requests.last.elapsed()
    }

    fn lock(&self) -> MutexGuard<'_, Requests> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Running<'a>(&'a Activity);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

struct Awake(Arc<Activity>);

impl Drop for Awake {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// Whether nothing is left to do. Photos that nobody has read do not count: phones do that, and each of
/// their requests keeps the service awake.
async fn is_done(store: &Store, sends: bool) -> sqlx::Result<bool> {
    if !sends {
        return Ok(true);
    }
    // Without those whose owner has to sign in again first.
    let waiting = sending::waiting(&mut *store.read().await?).await?;
    Ok(waiting.is_empty())
}

/// Returns once there was no request for that long and no work is left.
pub async fn unused(activity: &Activity, store: &Store, sends: bool, after: Duration) {
    loop {
        let quiet = activity.quiet_for();
        if quiet < after {
            sleep(after - quiet).await;
            continue;
        }
        match is_done(store, sends).await {
            // A request may have come in while the database was asked.
            Ok(true) if activity.quiet_for() >= after => return,
            Ok(_) => {}
            Err(error) => tracing::error!(%error, "cannot tell whether work is left"),
        }
        sleep(after.min(Duration::from_secs(15))).await;
    }
}
