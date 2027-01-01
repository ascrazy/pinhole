//! Looks for the businesses on the part of the map that the mapper sees, on a thread of its own.

use std::{
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use pinhole_core::{data::Bounds, places::overpass::Dated};

use crate::{
    atlas::{Atlas, Trouble},
    stale::Block,
    worker::{News, Tell},
};

/// The map has to be still for this long before anybody is asked.
const STILL: Duration = Duration::from_millis(400);
/// How long to wait after a failure. Without a connection, a request costs the server nothing.
const OFFLINE: Duration = Duration::from_secs(5);
const FIRST_REST: Duration = Duration::from_secs(30);
const LONGEST_REST: Duration = Duration::from_secs(6 * 60 * 60);

/// Why there are no places yet. It is tried again without anybody asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    NoConnection,
    Busy,
}

pub struct Scout(Sender<Option<Block>>);

impl Scout {
    /// The thread ends when this is dropped.
    pub fn start(atlas: Arc<Atlas>, tell: Tell) -> Self {
        let (wants, inbox) = channel();
        thread::spawn(move || look(|area| atlas.within(area), &inbox, &tell, STILL));
        Self(wants)
    }

    /// The part of the map that is not known. What was wanted before is not needed any more.
    pub fn want(&self, block: Option<Block>) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "it does not end before this"
        )]
        let _ = self.0.send(block);
    }
}

fn look(
    ask: impl Fn(Bounds) -> Result<Vec<Dated>, Trouble>,
    inbox: &Receiver<Option<Block>>,
    tell: &Tell,
    still: Duration,
) {
    let mut wanted = None::<Block>;
    let mut at = Instant::now();
    // Until when the server is left alone, and how often it refused in a row.
    let mut rest = at;
    let mut refusals = 0;
    loop {
        let news = match wanted {
            Some(_) => inbox.recv_timeout(at.max(rest).saturating_duration_since(Instant::now())),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match news {
            Ok(block) => {
                wanted = block;
                at = Instant::now() + still;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let Some(block) = wanted else { continue };
        let found = ask(block.bounds());
        let now = Instant::now();
        let found = match found {
            Ok(places) => {
                (wanted, refusals) = (None, 0);
                Ok(places)
            }
            Err(Trouble::NoConnection(_)) => {
                at = now + OFFLINE;
                Err(Why::NoConnection)
            }
            Err(Trouble::Refused(_, asked, _)) => {
                let pause = FIRST_REST.saturating_mul(1 << refusals.min(12));
                let pause = pause.min(LONGEST_REST).max(asked.unwrap_or_default());
                rest = now.checked_add(pause).unwrap_or(now + LONGEST_REST);
                refusals += 1;
                Err(Why::Busy)
            }
        };
        tell(News::Surveyed(block, found));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Mutex;

    use pinhole_core::data::Location;

    use super::*;
    use crate::map::View;

    fn block(lat: f64) -> Block {
        let centre = Location { lat, lon: 27.5 };
        Block::on(&View { centre, zoom: 17.0 }, (400.0, 800.0))
    }

    /// Runs until something is told, if the last wish needs that, and returns what was asked and what was told.
    fn run(
        answer: Result<Vec<Dated>, Trouble>,
        wishes: Vec<Option<Block>>,
    ) -> (usize, Vec<(Block, bool)>) {
        let (wants, inbox) = channel();
        let is_wanted = wishes.last().is_some_and(Option::is_some);
        let (still, start) = (Duration::from_millis(20), Instant::now());
        // All are there before it starts, so none of them stays the last one for long.
        for wish in wishes {
            wants.send(wish).unwrap();
        }
        let (tells, hears) = channel();
        let asked = Arc::new(Mutex::new(0));
        let told = Arc::new(Mutex::new(Vec::new()));
        let (count, list) = (Arc::clone(&asked), Arc::clone(&told));
        let tell: Tell = Arc::new(move |news| {
            if let News::Surveyed(block, found) = news {
                list.lock().unwrap().push((block, found.is_ok()));
                tells.send(()).unwrap();
            }
        });
        let ask = move |_| {
            assert!(start.elapsed() >= still, "the map may still move");
            *count.lock().unwrap() += 1;
            answer.clone()
        };
        let scout = thread::spawn(move || look(ask, &inbox, &tell, still));
        if is_wanted {
            hears.recv_timeout(Duration::from_secs(60)).unwrap();
        }
        // Time for what must not happen.
        thread::sleep(Duration::from_millis(200));
        drop(wants);
        scout.join().unwrap();
        let told = told.lock().unwrap().clone();
        (*asked.lock().unwrap(), told)
    }

    #[test]
    fn only_where_the_map_stops_is_asked_about() {
        let (here, there) = (block(53.9), block(53.95));
        assert_ne!(here, there);
        let (asked, told) = run(Ok(Vec::new()), vec![Some(here), Some(there)]);
        assert_eq!((asked, told), (1, vec![(there, true)]));
        let (asked, _) = run(Ok(Vec::new()), vec![Some(here), None]);
        assert_eq!(asked, 0, "the page is closed again");
    }

    #[test]
    fn a_server_that_refuses_is_left_alone() {
        let here = block(53.9);
        let busy = Trouble::Refused(429, None, String::new());
        let (asked, told) = run(Err(busy), vec![Some(here)]);
        assert_eq!((asked, told), (1, vec![(here, false)]));
    }
}
