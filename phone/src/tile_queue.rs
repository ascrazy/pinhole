//! Which pieces of the map to ask for next.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::map::Piece;

/// While the finger moves, the app asks for a tile again until it has heard that it is there.
const HEARD: Duration = Duration::from_secs(1);
/// How long to wait when the map server has a problem.
const REST: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct TileQueue {
    wanted: VecDeque<Piece>,
    /// Tiles that the app was given a moment ago.
    given: Vec<(Piece, Instant)>,
    rest: Option<Instant>,
}

impl TileQueue {
    /// Replaces those of an earlier view, which are not needed any more.
    pub fn want(&mut self, tiles: Vec<Piece>, now: Instant) {
        self.given
            .retain(|(_, at)| now.saturating_duration_since(*at) < HEARD);
        self.wanted = tiles.into();
        self.wanted
            .retain(|tile| self.given.iter().all(|(given, _)| given != tile));
    }

    pub fn next(&self, now: Instant) -> Option<Piece> {
        let rests = self.rest.is_some_and(|until| until > now);
        self.wanted.front().filter(|_| !rests).copied()
    }

    pub fn done(&mut self, tile: Piece, now: Instant) {
        self.wanted.retain(|wanted| *wanted != tile);
        self.given.push((tile, now));
        self.rest = None;
    }

    pub fn rest(&mut self, now: Instant) {
        self.rest = Some(now + REST);
    }

    /// None if there is nothing to wait for.
    pub fn rests_until(&self) -> Option<Instant> {
        self.rest.filter(|_| !self.wanted.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::TileId;

    fn tile(x: u32) -> Piece {
        Piece::colored(TileId { z: 18, x, y: 1 })
    }

    #[test]
    fn a_tile_on_its_way_to_the_screen_is_not_fetched_again() {
        let (mut queue, now) = (TileQueue::default(), Instant::now());
        queue.want(vec![tile(1), tile(2)], now);
        assert_eq!(queue.next(now), Some(tile(1)));
        queue.done(tile(1), now);
        // The finger moved while it was fetched, before the app knew that it is there.
        queue.want(vec![tile(1), tile(2), tile(3)], now);
        assert_eq!(queue.next(now), Some(tile(2)));
        // Much later, the app may have forgotten it.
        let later = now + HEARD;
        queue.want(vec![tile(1)], later);
        assert_eq!(queue.next(later), Some(tile(1)));
        // Without its colours, it is another picture.
        queue.done(tile(1), later);
        let quiet = Piece::quiet(tile(1).id);
        queue.want(vec![quiet], later);
        assert_eq!(queue.next(later), Some(quiet));
    }

    #[test]
    fn what_is_out_of_view_is_not_fetched() {
        let (mut queue, now) = (TileQueue::default(), Instant::now());
        queue.want(vec![tile(1), tile(2)], now);
        queue.want(vec![tile(8)], now);
        queue.done(tile(8), now);
        assert_eq!(queue.next(now), None);
    }

    #[test]
    fn only_the_map_waits_when_it_has_a_problem() {
        let (mut queue, now) = (TileQueue::default(), Instant::now());
        queue.want(vec![tile(1)], now);
        queue.rest(now);
        assert_eq!(
            (queue.next(now), queue.rests_until()),
            (None, Some(now + REST))
        );
        assert_eq!(queue.next(now + REST), Some(tile(1)));
        queue.want(Vec::new(), now);
        assert_eq!(queue.rests_until(), None);
    }
}
