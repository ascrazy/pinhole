//! Slow work that several requests may want at once, and that goes on when nobody waits for it any more.
//!
//! A phone can lose its connection, and proxies give up on requests that take too long. So a request
//! only waits for a while, and the phone asks again. Whatever it asked for was started once.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use tokio::{sync::watch, time::timeout};

pub struct Flights<T>(Mutex<HashMap<String, Flight<T>>>);

/// Something that is on its way.
pub struct Flight<T>(watch::Receiver<Option<T>>);

impl<T> Clone for Flight<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Clone> Flight<T> {
    /// None if it takes longer than this, or if it ended without a result.
    pub async fn wait(&mut self, at_most: Duration) -> Option<T> {
        let landed = timeout(at_most, self.0.wait_for(Option::is_some)).await;
        landed.ok()?.ok()?.clone()
    }
}

impl<T> Default for Flights<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

/// Removes a flight at its end, also if its work panics.
struct Landing<T>(Arc<Flights<T>>, String);

impl<T> Drop for Landing<T> {
    fn drop(&mut self) {
        self.0.lock().remove(&self.1);
    }
}

impl<T> Flights<T> {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Flight<T>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    pub fn get(&self, key: &str) -> Option<Flight<T>> {
        self.lock().get(key).cloned()
    }
}

impl<T: Clone + Send + Sync + 'static> Flights<T> {
    /// Starts the work, unless it is on its way already.
    pub fn start(
        self: &Arc<Self>,
        key: &str,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Flight<T> {
        let mut all = self.lock();
        if let Some(known) = all.get(key) {
            return known.clone();
        }
        let (tell, result) = watch::channel(None);
        let flight = Flight(result);
        all.insert(key.to_owned(), flight.clone());
        let landing = Landing(Arc::clone(self), key.to_owned());
        tokio::spawn(async move {
            let result = work.await;
            // First, so that whoever hears of the result and asks again starts anew.
            drop(landing);
            tell.send_replace(Some(result));
        });
        flight
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::time::sleep;

    use super::*;

    const SHORT: Duration = Duration::from_millis(20);

    #[tokio::test]
    async fn work_is_done_once_and_goes_on_without_anyone_waiting() {
        let flights = Arc::new(Flights::default());
        let count = Arc::new(AtomicUsize::new(0));
        let work = || {
            let count = Arc::clone(&count);
            async move {
                sleep(SHORT * 5).await;
                count.fetch_add(1, Ordering::SeqCst) + 1
            }
        };
        let mut first = flights.start("a", work());
        let mut second = flights.start("a", work());
        assert_eq!(first.wait(SHORT).await, None);
        drop(first);
        assert_eq!(second.wait(SHORT * 100).await, Some(1));
        assert!(flights.is_empty() && flights.get("a").is_none());
        assert_eq!(flights.start("a", work()).wait(SHORT * 100).await, Some(2));
    }

    #[tokio::test]
    async fn a_panic_does_not_block_the_next_try() {
        let flights = Arc::new(Flights::<u8>::default());
        let mut flight = flights.start("a", async { panic!("as planned") });
        assert_eq!(flight.wait(SHORT * 100).await, None);
        assert!(flights.is_empty());
    }
}
