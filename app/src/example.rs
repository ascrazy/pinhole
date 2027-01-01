//! An example photo, for those who want to see what the app does before they connect anything. It is part of the
//! app, and so is everything that an AI and the map would say about it. So nobody is asked about it, and it is
//! never published. Its ticket is the only one of the walk [`EXAMPLE`]. See docs/flow.md.

use std::{
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use pinhole_core::{
    data::{Match, NewFact},
    places::overpass::Area,
    record::Work,
};
use rune::LocalTime;
use serde::Deserialize;

/// `example/make.py` draws it. What is on it is in door.json as well.
const PHOTO: &[u8] = include_bytes!("../example/door.jpg");
/// The middle of it, for the button.
pub const SMALL: &[u8] = include_bytes!("../example/small.jpg");
/// The time in its metadata. The real one is as long.
const NO_TIME: &[u8] = b"2000:01:01 00:00:00";
/// What the ticket says instead of the name of a model.
pub const MODEL: &str = "example";

/// What is known about the photo.
#[derive(Deserialize)]
pub struct Known {
    pub facts: Vec<NewFact>,
    pub found: Match,
    /// What is on the map around it. All of it is made up.
    pub area: Area,
}

#[expect(
    clippy::expect_used,
    reason = "it is a part of the app, and a test reads it"
)]
pub static KNOWN: LazyLock<Known> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../example/door.json")).expect("door.json fits")
});

/// The photo as if it was taken now. Otherwise, it would be an old one, and so would the date of the check.
pub fn photo() -> Vec<u8> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = LocalTime::at(now.unwrap_or_default().as_millis() as i64);
    let time = format!(
        "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    );
    let mut photo = PHOTO.to_vec();
    let at = photo.windows(NO_TIME.len()).position(|it| it == NO_TIME);
    if let Some(place) = at.and_then(|at| photo.get_mut(at..at + NO_TIME.len()))
        && place.len() == time.len()
    {
        place.copy_from_slice(time.as_bytes());
    }
    photo
}

/// How long it takes, so that the mapper sees what happens. An AI needs longer.
pub fn time_for(work: Work) -> Duration {
    Duration::from_millis(match work {
        Work::Read => 2500,
        Work::Find => 1500,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use pinhole_core::{
        data::{Clock, Taken},
        places::{REACH, distance},
    };

    use super::*;

    #[test]
    fn the_photo_is_from_today_and_beside_the_cafe() {
        let photo = photo();
        let time = Clock::of_photo(&photo).local.unwrap();
        assert!(
            time.starts_with(&crate::edits::today().to_string()),
            "{time}"
        );
        let at = Taken::of_photo(&photo).location().unwrap();
        let at = (at.lat, at.lon);
        assert!(KNOWN.area.covers(at, REACH), "nobody asks for the map");
        let cafe = &KNOWN.area.places[0];
        assert!(distance(at, (cafe.lat, cafe.lon)) < 20.0);
        assert_eq!(cafe.object, KNOWN.found.places[0].0);
    }
}
