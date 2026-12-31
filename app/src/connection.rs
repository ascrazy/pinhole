//! Whether the services that the app needs can be reached. Most failures are over a moment later, so they are
//! only news after a while.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// A phone that wakes up needs a moment to find its network.
pub const SOON: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Service {
    /// Our server.
    Pinhole,
    /// Where the map comes from.
    Atlas,
    /// Where edits go.
    OpenStreetMap,
}

#[derive(Default)]
pub struct Connection(Mutex<HashMap<Service, (Instant, String)>>);

impl Connection {
    fn lock(&self) -> MutexGuard<'_, HashMap<Service, (Instant, String)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Without a signal, a request can take long to fail, so what counts is its `start`.
    pub fn fails(&self, service: Service, start: Instant, why: &str) {
        let mut all = self.lock();
        let known = all.entry(service).or_insert_with(|| (start, String::new()));
        known.1 = why.to_owned();
    }

    /// Returns whether that is news.
    pub fn works(&self, service: Service) -> bool {
        self.lock().remove(&service).is_some()
    }

    /// Nobody asks it any more.
    pub fn forget(&self) {
        self.lock().clear();
    }

    /// Why something cannot be reached, once that lasts.
    pub fn trouble(&self) -> Option<String> {
        let all = self.lock();
        let lasting = all.values().filter(|(since, _)| since.elapsed() >= SOON);
        let first = lasting.min_by_key(|(since, _)| *since);
        first.map(|(_, why)| why.clone())
    }

    /// Whether there may be news without anything else happening.
    pub fn is_uncertain(&self) -> bool {
        self.lock()
            .values()
            .any(|(since, _)| since.elapsed() < SOON)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_what_lasts_is_news() {
        let connection = Connection::default();
        let long_ago = Instant::now().checked_sub(SOON).unwrap();
        connection.fails(Service::Atlas, Instant::now(), "a");
        assert!(connection.trouble().is_none() && connection.is_uncertain());
        connection.fails(Service::Pinhole, long_ago, "b");
        connection.fails(Service::Pinhole, Instant::now(), "c");
        assert_eq!(
            connection.trouble().as_deref(),
            Some("c"),
            "since the first failure"
        );
        assert!(connection.works(Service::Pinhole) && !connection.works(Service::Pinhole));
        assert_eq!(connection.trouble(), None);
    }
}
