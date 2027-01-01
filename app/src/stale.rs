//! Places around the mapper that nobody has changed on OpenStreetMap for a while, so that a walk can lead past them.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant, SystemTime},
};

use chrono::{DateTime, Utc};
use pinhole_core::{
    data::{Bounds, Location, ObjectId, Tags, Ticket, TicketState},
    places::{Element, overpass::Dated},
    record::WITHOUT_PHOTO,
    rules::removal::removed,
};
use pinhole_design::{Age, TextSize};
use rune::{Drag, Phase, Tx};
use rune_kit::NavigationStack;

use crate::{
    app::{Menu, Page, State},
    labels::count,
    location::Fix,
    map::{TileId, View},
    scout::Why,
    screens::stale::room,
    worker::Command,
};

/// A place that was changed in the last three months is not shown.
pub const FRESH_DAYS: i64 = 90;
/// What is known about the map is known for whole squares of this zoom. One is about 360 metres wide in Minsk.
const SQUARE: u8 = 16;
/// Farther out, there would be too many places to ask for.
pub const CLOSE_ENOUGH: f64 = 15.5;
/// A few streets, as far as one walks in some minutes.
const START: f64 = 16.5;
/// Where the map begins if nothing says where the mapper is: the centre of Minsk.
const MINSK: Location = Location {
    lat: 53.9023,
    lon: 27.5619,
};
/// Afterwards, somebody may have changed them.
const KEPT: Duration = Duration::from_secs(15 * 60);
/// More pins than this hide each other, and make the map slow.
pub const MOST: usize = 250;
/// How far from a pin a finger can be.
const REACH: f32 = 30.0;

/// A rectangle of squares, all of them included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    west: u32,
    north: u32,
    east: u32,
    south: u32,
}

impl Block {
    /// All squares that are on the screen.
    pub fn on(view: &View, size: (f32, f32)) -> Self {
        let first = TileId::of(view.location(size, (0.0, 0.0)), SQUARE);
        let last = TileId::of(view.location(size, size), SQUARE);
        Self {
            west: first.x,
            north: first.y,
            east: last.x.max(first.x),
            south: last.y.max(first.y),
        }
    }

    fn squares(self) -> impl Iterator<Item = (u32, u32)> {
        (self.west..=self.east).flat_map(move |x| (self.north..=self.south).map(move |y| (x, y)))
    }

    /// The smallest one with all of these.
    fn around(squares: impl Iterator<Item = (u32, u32)>) -> Option<Self> {
        squares.fold(None, |all: Option<Self>, (x, y)| {
            let all = all.unwrap_or(Self {
                west: x,
                north: y,
                east: x,
                south: y,
            });
            Some(Self {
                west: all.west.min(x),
                north: all.north.min(y),
                east: all.east.max(x),
                south: all.south.max(y),
            })
        })
    }

    pub fn bounds(self) -> Bounds {
        let corner = |x, y| TileId { z: SQUARE, x, y }.corner();
        let first = corner(self.west, self.north);
        let last = corner(self.east + 1, self.south + 1);
        Bounds {
            south: last.lat,
            west: first.lon,
            north: first.lat,
            east: last.lon,
        }
    }
}

/// A place that has not been changed for a while.
#[derive(Debug, Clone, PartialEq)]
pub struct Stale {
    pub object: ObjectId,
    pub version: i64,
    pub location: Location,
    pub tags: Tags,
    /// As OpenStreetMap says it.
    pub changed_at: String,
    /// How long ago that was.
    pub days: i64,
}

impl Stale {
    /// None if it was changed a short time ago.
    fn new(Dated { place, changed_at }: Dated, now: DateTime<Utc>) -> Option<Self> {
        let changed = DateTime::parse_from_rfc3339(&changed_at).ok()?;
        let days = (now - changed.to_utc()).num_days();
        (days >= FRESH_DAYS).then_some(Self {
            object: place.object,
            version: place.version,
            location: Location {
                lat: place.lat,
                lon: place.lon,
            },
            tags: place.tags,
            changed_at,
            days,
        })
    }

    /// As the map has it.
    pub fn element(&self) -> Element {
        Element {
            object: self.object,
            version: self.version,
            lat: self.location.lat,
            lon: self.location.lon,
            tags: self.tags.clone(),
        }
    }

    /// Whether this app can take it off the map.
    pub fn can_be_removed(&self) -> bool {
        removed(self.object, &self.tags).is_some()
    }

    pub fn age(&self) -> Age {
        match self.days / 365 {
            0 => Age::Months,
            1 | 2 => Age::Years,
            _ => Age::Long,
        }
    }

    /// "5 months ago", "2 years ago".
    pub fn ago(&self) -> String {
        let (n, unit) = self.span();
        format!("{} ago", count(n, unit))
    }

    /// The same beside a name on the map: "5 mo", "2 y".
    pub fn short_age(&self) -> String {
        match self.span() {
            (n, "month") => format!("{n} mo"),
            (n, _) => format!("{n} y"),
        }
    }

    fn span(&self) -> (usize, &'static str) {
        let days = usize::try_from(self.days).unwrap_or_default();
        if days < 365 {
            // Twelve months of 30 days are not a year yet.
            ((days / 30).clamp(1, 11), "month")
        } else {
            (days / 365, "year")
        }
    }
}

struct Square {
    read_at: Instant,
    places: Vec<Stale>,
}

/// What the page with these places knows.
#[derive(Default)]
pub struct Survey {
    squares: HashMap<(u32, u32), Square>,
    /// What the mapper has changed since the app was started. Overpass hears of it a little later.
    published: HashSet<ObjectId>,
    /// What the worker looks for now.
    asked: Option<Block>,
    pub trouble: Option<Why>,
    /// Where the mapper is, and how exact that is, in metres.
    pub here: Option<(Location, f32)>,
    /// Whether Android has not said yet where the mapper is, or that it will not.
    waits: bool,
    /// Whether the map stays where it is, whatever Android says.
    is_settled: bool,
    /// Whether the mapper asked to see where they are, and has no answer yet.
    insists: bool,
    /// The place whose card is open.
    pub chosen: Option<ObjectId>,
}

/// The places on the screen.
pub struct Shown<'a> {
    /// The oldest ones first, with where they are on the screen.
    pub places: Vec<(&'a Stale, (f32, f32))>,
    /// How many of them are old enough for the mapper, also if they are too many for the map.
    pub all: usize,
    /// How many there are of any age.
    pub any_age: usize,
}

/// What the page says at its top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Locating,
    TooFar,
    Looking,
    Trouble(Why),
    Found,
}

impl Survey {
    /// Where the map has to be looked at again: all squares on it that are not known, or too old.
    fn missing(&self, view: &View, size: (f32, f32)) -> Option<Block> {
        if view.zoom < CLOSE_ENOUGH {
            return None;
        }
        let is_known = |square: &(u32, u32)| {
            let known = self.squares.get(square);
            known.is_some_and(|known| known.read_at.elapsed() < KEPT)
        };
        Block::around(
            Block::on(view, size)
                .squares()
                .filter(|square| !is_known(square)),
        )
    }

    fn add(&mut self, block: Block, found: Vec<Dated>, now: DateTime<Utc>) {
        self.squares
            .retain(|_, square| square.read_at.elapsed() < KEPT);
        for square in block.squares() {
            let empty = Square {
                read_at: Instant::now(),
                places: Vec::new(),
            };
            self.squares.insert(square, empty);
        }
        let old = found.into_iter().filter_map(|place| Stale::new(place, now));
        for place in old.filter(|place| !self.published.contains(&place.object)) {
            let TileId { x, y, .. } = TileId::of(place.location, SQUARE);
            // The middle of a large area can be in a square that nobody asked for.
            if let Some(square) = self.squares.get_mut(&(x, y))
                && square
                    .places
                    .iter()
                    .all(|known| known.object != place.object)
            {
                square.places.push(place);
            }
        }
    }

    /// The mapper has just changed these, so they are not old any more.
    pub fn published(&mut self, objects: &[ObjectId]) {
        self.published.extend(objects);
        for square in self.squares.values_mut() {
            square
                .places
                .retain(|place| !objects.contains(&place.object));
        }
        self.chosen.take_if(|chosen| objects.contains(chosen));
    }

    /// This place is not as the phone knows it, so its surroundings have to be read again.
    pub fn is_outdated(&mut self, object: ObjectId) {
        let has_it = |square: &Square| square.places.iter().any(|place| place.object == object);
        self.squares.retain(|_, square| !has_it(square));
        self.chosen.take_if(|chosen| *chosen == object);
    }

    fn places(&self) -> impl Iterator<Item = &Stale> {
        self.squares.values().flat_map(|square| &square.places)
    }

    pub fn chosen(&self) -> Option<&Stale> {
        let chosen = self.chosen?;
        self.places().find(|place| place.object == chosen)
    }
}

impl State {
    pub fn map_edit(&self, object: ObjectId) -> Option<&Ticket> {
        self.tickets(WITHOUT_PHOTO)
            .iter()
            .find(|ticket| ticket.place.as_ref().and_then(|place| place.object) == Some(object))
    }

    pub fn edit_place(&mut self, object: ObjectId, tx: &mut Tx) {
        if *self.pages.top() != Page::Stale || self.is_going(object) {
            return;
        }
        if let Some(ticket) = self.map_edit(object) {
            if ticket.state == TicketState::NeedsReview {
                self.show_photo(WITHOUT_PHOTO.into(), ticket.id.clone(), tx);
            }
        } else if let Some(place) = self.survey.chosen().filter(|p| p.object == object) {
            self.send(Command::EditPlace(place.element()));
        }
    }

    pub fn open_stale(&mut self, tx: &mut Tx) {
        if !matches!(self.pages.top(), Page::Home | Page::Settings) || !self.is_signed_in {
            return;
        }
        self.notice = None;
        self.map = View {
            centre: self.start_of_survey(),
            zoom: START,
        };
        // Places are looked for as soon as the size is known.
        self.map_size = (0.0, 0.0);
        self.survey.chosen = None;
        self.survey.trouble = None;
        self.survey.asked = None;
        self.survey.waits = true;
        self.survey.is_settled = false;
        self.survey.insists = false;
        NavigationStack::push(&mut self.pages, Page::Stale, tx);
        self.send(Command::Locate(true));
    }

    /// Where the mapper was a moment ago, or took their last photo.
    fn start_of_survey(&self) -> Location {
        let here = self.survey.here.map(|(at, _)| at);
        let tickets = self.details.values().flat_map(|detail| &detail.tickets);
        // The example is always from today, and far away from most mappers.
        let own = tickets.filter(|ticket| !ticket.is_example);
        let photos = own.filter_map(|ticket| {
            let time = ticket.photos.first()?.captured_local.as_deref();
            Some((time, ticket.location?))
        });
        let last = || Some(photos.max_by_key(|(time, _)| *time)?.1);
        here.or_else(last).unwrap_or(MINSK)
    }

    pub fn left_stale(&mut self) {
        self.send(Command::Locate(false));
        if self.survey.asked.take().is_some() {
            self.send(Command::Survey(None));
        }
    }

    pub fn size_stale(&mut self, size: (f32, f32)) {
        if *self.pages.top() == Page::Stale && self.map_size != size {
            self.map_size = size;
            self.want_tiles();
            self.want_stale();
        }
    }

    /// Asks for the places on the screen that are not known. Before it is clear where the mapper is, that would
    /// only cost the server something.
    pub fn want_stale(&mut self) {
        let is_waiting = self.survey.waits && !self.survey.is_settled;
        if *self.pages.top() != Page::Stale || self.map_size == (0.0, 0.0) || is_waiting {
            return;
        }
        let missing = self.survey.missing(&self.map, self.map_size);
        if missing != self.survey.asked {
            self.survey.asked = missing;
            self.send(Command::Survey(missing));
        }
    }

    pub fn surveyed(&mut self, block: Block, found: Result<Vec<Dated>, Why>) {
        match found {
            Ok(places) => {
                self.survey.trouble = None;
                self.survey.add(block, places, SystemTime::now().into());
                self.survey.asked.take_if(|asked| *asked == block);
                self.want_stale();
            }
            Err(why) => self.survey.trouble = Some(why),
        }
    }

    /// Android says where the mapper is, or that it will not.
    pub fn located(&mut self, fix: Fix) {
        self.survey.waits = false;
        let insists = std::mem::take(&mut self.survey.insists);
        let is_open = *self.pages.top() == Page::Stale;
        match fix {
            Fix::At {
                location,
                accuracy_m,
            } => {
                self.survey.here = Some((location, accuracy_m));
                if is_open && (insists || !self.survey.is_settled) {
                    self.show_point(location);
                }
            }
            Fix::Refused if is_open && insists => {
                self.notice = Some(
                    "Pinhole is not allowed to see where you are. Android's settings can change that."
                        .into(),
                );
            }
            Fix::Unknown if is_open && insists => {
                self.notice = Some("Your phone does not know where you are right now.".into());
            }
            Fix::Refused | Fix::Unknown => {}
        }
        self.want_stale();
    }

    fn show_point(&mut self, centre: Location) {
        self.survey.is_settled = true;
        let zoom = self.map.zoom.max(START);
        self.move_map(View { centre, zoom });
    }

    /// The button that leads back to where the mapper is.
    pub fn show_here(&mut self) {
        self.survey.chosen = None;
        if let Some((here, _)) = self.survey.here {
            return self.show_point(here);
        }
        self.survey.insists = true;
        self.survey.waits = true;
        self.send(Command::Locate(true));
    }

    pub fn touch_stale(&mut self, drag: &Drag, text: TextSize, tx: &mut Tx) {
        if drag.phase == Phase::Move {
            self.survey.is_settled = true;
        }
        if self.drag_map(drag, tx) {
            self.tap_stale((drag.x, drag.y), drag.clicks, text);
        }
    }

    pub fn pinch_stale(&mut self, at: Option<(f32, f32)>, delta: f32) {
        self.survey.is_settled = true;
        self.pinch_map(at, delta);
    }

    /// Opens the card of the place at this point, or closes it. Tapping twice comes closer.
    fn tap_stale(&mut self, (x, y): (f32, f32), clicks: u32, text: TextSize) {
        let shown = self.shown_stale().places.into_iter();
        let far = shown.map(|(place, at)| (place, (at.0 - x).hypot(at.1 - y)));
        let closest = far
            .filter(|(_, far)| *far < REACH)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let found = closest.map(|(place, _)| (place.object, place.location));
        let before = std::mem::replace(&mut self.survey.chosen, found.map(|(object, _)| object));
        if let Some((_, location)) = found {
            self.survey.is_settled = true;
            let room = self.room_for_card(text);
            self.move_map(self.map.with_room(self.map_size, location, room));
        } else if before.is_none() && clicks == 2 {
            self.survey.is_settled = true;
            self.come_closer((x, y));
        }
    }

    /// What the open place needs around it.
    fn room_for_card(&self, text: TextSize) -> [f32; 4] {
        let problem = self
            .survey
            .chosen
            .and_then(|object| self.removal_of(object));
        let problem = problem.and_then(|ticket| ticket.problem.as_deref());
        room(text, &self.messages(), problem)
    }

    pub fn shown_stale(&self) -> Shown<'_> {
        let size = self.map_size;
        let is_on = |(x, y): (f32, f32)| (0.0..size.0).contains(&x) && (0.0..size.1).contains(&y);
        let mut places: Vec<_> = self
            .survey
            .places()
            .map(|place| (place, self.map.position(size, place.location)))
            .filter(|(_, at)| is_on(*at))
            .collect();
        let any_age = places.len();
        places.retain(|(place, _)| place.age() >= self.oldness);
        let chosen = self.survey.chosen;
        places.sort_by_key(|(place, _)| {
            (
                chosen != Some(place.object),
                std::cmp::Reverse(place.days),
                place.object,
            )
        });
        let all = places.len();
        places.truncate(MOST);
        Shown {
            places,
            all,
            any_age,
        }
    }

    /// Opens the drawer that says how old a place has to be.
    pub fn open_ages(&mut self) {
        // Its card would be behind the drawer.
        self.survey.chosen = None;
        self.menu = Some(Menu::Ages);
    }

    /// Only places that are at least this old stay on the map, also the next time.
    pub fn show_from(&mut self, age: Age) {
        if self.oldness != age {
            self.oldness = age;
            self.send(Command::ShowFrom(age));
        }
    }

    pub fn stale_status(&self) -> Status {
        let survey = &self.survey;
        if survey.waits && (survey.insists || !survey.is_settled) {
            Status::Locating
        } else if self.map.zoom < CLOSE_ENOUGH {
            Status::TooFar
        } else if survey.asked.is_some() {
            survey.trouble.map_or(Status::Looking, Status::Trouble)
        } else {
            Status::Found
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub mod tests {
    use pinhole_core::places::Element;

    use super::*;

    const SIZE: (f32, f32) = (390.0, 844.0);

    /// A shop that was changed this many days ago.
    pub fn shop(id: i64, at: Location, days: u64) -> Dated {
        let changed = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60 + 60);
        Dated {
            place: Element {
                object: format!("node/{id}").parse().unwrap(),
                version: 1,
                lat: at.lat,
                lon: at.lon,
                tags: [("shop", "tea"), ("name", "Tea")]
                    .map(|(key, value)| (key.to_owned(), value.to_owned()))
                    .into(),
            },
            changed_at: DateTime::<Utc>::from(changed).to_rfc3339(),
        }
    }

    fn view(zoom: f64) -> View {
        View {
            centre: MINSK,
            zoom,
        }
    }

    #[test]
    fn a_block_covers_the_screen() {
        let view = view(START);
        let bounds = Block::on(&view, SIZE).bounds();
        for at in [(0.0, 0.0), SIZE] {
            let Location { lat, lon } = view.location(SIZE, at);
            assert!((bounds.south..=bounds.north).contains(&lat), "{lat}");
            assert!((bounds.west..=bounds.east).contains(&lon), "{lon}");
        }
        let most = Block::on(&self::view(CLOSE_ENOUGH), SIZE).squares().count();
        assert!(most <= 24, "{most} squares are a small request");
    }

    #[test]
    fn only_what_is_not_known_is_missing() {
        let mut survey = Survey::default();
        let here = view(START);
        let all = survey.missing(&here, SIZE).unwrap();
        assert_eq!(all, Block::on(&here, SIZE));
        survey.add(all, Vec::new(), Utc::now());
        assert_eq!(survey.missing(&here, SIZE), None);
        // One screen to the east, without what both have.
        let there = here.dragged(-SIZE.0, 0.0);
        let more = survey.missing(&there, SIZE).unwrap();
        assert!(more.west > all.east && more.north == all.north);
        assert_eq!(survey.missing(&view(CLOSE_ENOUGH - 0.1), SIZE), None);
    }

    #[test]
    fn what_was_changed_a_short_time_ago_is_left_out() {
        let mut survey = Survey::default();
        let block = Block::on(&view(START), SIZE);
        let days = [89, 90, 364, 365, 1094, 1095];
        let shops = (1..).zip(days).map(|(id, days)| shop(id, MINSK, days));
        // Another one is far away from where somebody asked.
        let far = Location {
            lat: 52.0,
            lon: 21.0,
        };
        survey.add(
            block,
            shops.chain([shop(9, far, 900)]).collect(),
            Utc::now(),
        );
        let mut all: Vec<_> = survey.places().collect();
        all.sort_by_key(|place| place.days);
        let words: Vec<_> = all
            .iter()
            .map(|place| (place.ago(), place.short_age(), place.age()))
            .collect();
        let expected = [
            ("3 months ago", "3 mo", Age::Months),
            ("11 months ago", "11 mo", Age::Months),
            ("1 year ago", "1 y", Age::Years),
            ("2 years ago", "2 y", Age::Years),
            ("3 years ago", "3 y", Age::Long),
        ];
        assert_eq!(
            words,
            expected.map(|(ago, short, age)| (ago.to_owned(), short.to_owned(), age))
        );
    }
}
