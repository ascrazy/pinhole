//! One photo on the whole screen.

use rune::{Color, Drag, El, GesturePhase, MagnifyEvent, Tx, col, el};

use super::{
    OFFLINE,
    map::{EDGE, round_back},
    messages_or,
    photo::{OFFLINE_AND_SMALL, copies},
};
use crate::{
    app::{STILL, State, Ui},
    viewer::{Focus, Placement},
};

/// Width over height of a photo that nothing is known about yet.
const USUAL: f32 = 3.0 / 4.0;

/// Without the numbers, because they cover some of the photo.
pub fn screen(s: &State, ui: &Ui, sha256: &str) -> El {
    // The clock stays above it and Android's own buttons below it, so that nothing covers the photo.
    let size = (ui.width, ui.height - ui.top - ui.bottom);
    let shape = shape(s, sha256);
    let shown = Focus::on(size, shape, None);
    let Placement { x, y, w, h } = s.picture_by_hand.unwrap_or(shown).place(size, shape);
    let whole = el().key("picture-photo").absolute(x, y).size(w, h);
    let photo = el()
        .key("picture")
        .label("Photo")
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .fill(Color::BLACK)
        .child(copies(s, sha256, whole))
        .click_slop(STILL)
        // All of it again, after fingers moved it.
        .on_press(|s: &mut State| s.picture_by_hand = None)
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            s.drag_photo((size, shape), shown, drag, tx);
        })
        .on_magnify(move |s: &mut State, pinch: MagnifyEvent, _: &mut Tx| {
            let is_over = pinch.phase == GesturePhase::Ended;
            let at = (!is_over).then_some((pinch.x, pinch.y));
            s.pinch_photo((size, shape), shown, at, pinch.delta);
            true
        });
    let is_small = s.photo(sha256).is_some_and(|photo| photo.on_server) && !s.has_sharp(sha256);
    let offline = if is_small { OFFLINE_AND_SMALL } else { OFFLINE };
    el().w_full()
        .h_full()
        .child(photo)
        .child(round_back(&ui.theme, "picture-back", "Back").absolute(EDGE, 6.0))
        .child(
            col()
                .pin(Some(EDGE), Some(60.0), Some(EDGE), None)
                .child(messages_or(s, ui, "picture", Some(offline))),
        )
}

/// Width over height. Of a new photo, the small copy has to say it.
fn shape(s: &State, sha256: &str) -> f32 {
    let known = s.photo(sha256).map(|photo| (photo.width, photo.height));
    if let Some((width, height)) = known {
        return width as f32 / height as f32;
    }
    let size = s.thumbnails.get(sha256).and_then(|image| image.size());
    size.map_or(USUAL, |[width, height]| width as f32 / height as f32)
}
