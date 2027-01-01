//! The quiet map behind the place of a photo: only its streets and houses, in the colour of the text.

use pinhole_core::data::{Location, Ticket};
use pinhole_design::{PIN, ROW_SIDE};

use crate::{
    app::{Page, State},
    map::{Piece, Tile, TileId, View},
    review::Sent,
    worker::Command,
};

/// Shows the houses around the place. The neighbouring photos of a walk mostly share a square.
const ZOOM: f64 = 17.4;
/// How much darker than white open ground is. It gets the colour of the card.
const GROUND: u32 = 16;
/// Everything this much darker than the ground looks the same. Houses are, so names and signs, which are
/// darker, don't stand out behind the words.
const DARKEST: u32 = 56;
/// How many squares stay in memory, each with 256 KB. A card shows up to four.
const KEPT: usize = 24;

/// A square of the map without its colours: white, and the darker the map, the less it lets through.
#[derive(Debug, PartialEq)]
pub struct Quiet {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Quiet {
    /// None if it is no image.
    pub fn new(bytes: &[u8]) -> Option<Self> {
        let mut image = image::load_from_memory(bytes).ok()?.into_rgba8();
        for pixel in image.pixels_mut() {
            let [r, g, b, _] = pixel.0.map(u32::from);
            let light = (54 * r + 183 * g + 19 * b) >> 8;
            let dark = (255 - light).saturating_sub(GROUND).min(DARKEST) * 255 / DARKEST;
            pixel.0 = [255, 255, 255, dark as u8];
        }
        let (width, height) = image.dimensions();
        Some(Self {
            width,
            height,
            pixels: image.into_raw(),
        })
    }
}

/// The part of the map on a card of this size, with the place below the card's pin.
fn view(place: Location, size: (f32, f32)) -> View {
    let centre = View {
        centre: place,
        zoom: ZOOM,
    };
    centre.dragged(ROW_SIDE + PIN / 2.0 - size.0 / 2.0, 0.0)
}

impl State {
    /// The squares behind the place of a photo. None while it is not known where the place is: when
    /// the mapper has just chosen another one, the server has to answer first.
    fn card_tiles(&self, ticket: &Ticket) -> Option<Vec<Tile>> {
        let place = ticket.place.as_ref()?.location?;
        let moves = matches!(self.draft(&ticket.id).sent, Some(Sent::Place(..)));
        let is_measured = self.card_size.0 > 0.0;
        (is_measured && !moves).then(|| view(place, self.card_size).tiles(self.card_size))
    }

    /// Those that are there already.
    pub fn shown_card_tiles(&self, ticket: &Ticket) -> Vec<(Tile, &rune::Image)> {
        let tiles = self.card_tiles(ticket).unwrap_or_default();
        let shown = |tile: Tile| Some((tile, self.quiet_tiles.get(&tile.id)?));
        tiles.into_iter().filter_map(shown).collect()
    }

    /// The size depends on the phone and on its text size.
    pub fn size_card(&mut self, size: (f32, f32)) {
        self.card_size = size;
        self.fetch_card_tiles();
    }

    /// Fetches what is missing behind the place on the screen. Never before it is on the screen,
    /// because OpenStreetMap does not allow that.
    pub fn fetch_card_tiles(&mut self) {
        let ticket = match self.page() {
            // A step has the screen for itself, and may show a map of its own.
            Page::Photo { ticket_id, .. } => self
                .any_ticket(ticket_id)
                .filter(|ticket| self.current_step(ticket).is_none()),
            Page::Removal => self.removing.as_ref().map(|removing| &removing.ticket),
            _ => return,
        };
        let Some(tiles) = ticket.and_then(|ticket| self.card_tiles(ticket)) else {
            return;
        };
        let shown: Vec<TileId> = tiles.iter().map(|tile| tile.id).collect();
        if self.quiet_tiles.len() > KEPT {
            self.quiet_tiles.retain(|id, _| shown.contains(id));
        }
        let missing: Vec<_> = shown
            .into_iter()
            .filter(|id| !self.quiet_tiles.contains_key(id))
            .map(Piece::quiet)
            .collect();
        if missing != self.card_asked {
            self.card_asked.clone_from(&missing);
            self.send(Command::Tiles(missing));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_place_is_below_the_pin() {
        let place = Location {
            lat: 52.2297,
            lon: 21.0122,
        };
        let size = (358.0, 64.0);
        let view = view(place, size);
        let (x, y) = view.position(size, place);
        assert!((x - 29.0).abs() < 0.1 && (y - 32.0).abs() < 0.1, "{x} {y}");
        assert!((1..=4).contains(&view.tiles(size).len()));
    }

    #[test]
    fn names_are_no_darker_than_houses() {
        let colors = [[255; 3], [242, 239, 233], [181, 173, 165], [0; 3]];
        let image = image::RgbImage::from_fn(4, 1, |x, _| image::Rgb(colors[x as usize]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let quiet = Quiet::new(&bytes.into_inner()).unwrap();
        assert_eq!((quiet.width, quiet.height), (4, 1));
        let dark: Vec<_> = quiet.pixels.chunks(4).map(|pixel| pixel[3]).collect();
        assert_eq!(dark, [0, 0, 255, 255], "road, ground, house, name");
        assert!(Quiet::new(b"no image").is_none());
    }
}
