//! A bar with a few stops. Everything from the handle on counts.

use std::rc::Rc;

use rune::{Align, Color, Drag, El, Phase, Tx, col, el, row, text};

use crate::{
    components::floating,
    theme::{SMALL, Theme},
};

/// One place on the bar where the handle can be.
pub struct Stop {
    /// Above its name.
    pub sign: El,
    pub name: &'static str,
}

/// Size of the handle, and height of what a finger can touch.
const HANDLE: f32 = 28.0;
const TOUCH: f32 = 44.0;
const LINE: f32 = 6.0;
/// What does not count.
const PALE: f32 = 0.35;

/// The stop that is closest to `x` on a bar this wide.
fn closest(x: f32, width: f32, count: usize) -> usize {
    let part = (x / width.max(1.0)).clamp(0.0, 1.0);
    ((part * count as f32) as usize).min(count.saturating_sub(1))
}

/// A bar over the whole `width`, with the handle at the stop `at`. `label` says what it is for. It calls `choose`
/// when the handle gets to another stop, also while a finger still moves it.
#[must_use]
pub fn stops<S: 'static>(
    t: &Theme,
    key: &str,
    label: &str,
    width: f32,
    at: usize,
    all: Vec<Stop>,
    choose: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    let count = all.len();
    let last = count.saturating_sub(1);
    let choose = Rc::new(choose);
    let value = all.get(at).map_or("", |stop| stop.name);
    let part = width / count.max(1) as f32;
    let middle = |n: usize| part * (n as f32 + 0.5);

    let names = all.into_iter().enumerate().map(|(n, stop)| {
        let choose = Rc::clone(&choose);
        col()
            .key(format!("{key}-{n}"))
            .w(part)
            .gap(6.0)
            .items_center()
            // Screen readers move the handle instead.
            .a11y_hidden()
            .opacity(if n < at { PALE } else { 1.0 })
            .child(el().h(44.0).center().child(stop.sign))
            .child(
                text(stop.name)
                    .font(t.font(SMALL))
                    .color(t.text)
                    .max_w(part)
                    .align(Align::Center)
                    .wrap(),
            )
            .on_press(move |s: &mut S, tx: &mut Tx| choose(s, n, tx))
    });

    let line = |from: f32, color: Color| {
        el().absolute(from, (TOUCH - LINE) / 2.0)
            .size(width - from, LINE)
            .radius(LINE / 2.0)
            .fill(color)
    };
    let dot = |n: usize| {
        let color = if n < at { t.text_secondary } else { t.raised };
        el().absolute(middle(n) - 2.0, TOUCH / 2.0 - 2.0)
            .size(4.0, 4.0)
            .radius(2.0)
            .fill(color)
    };
    let handle = floating(
        el().key(format!("{key}-handle"))
            .absolute(middle(at) - HANDLE / 2.0, (TOUCH - HANDLE) / 2.0)
            .size(HANDLE, HANDLE)
            .radius(HANDLE / 2.0)
            .fill(Color::WHITE)
            .border(1.0, Color::BLACK.alpha(0.12)),
    );
    let [dragged, stepped, set] = [0; 3].map(|_| Rc::clone(&choose));
    let bar = el()
        .key(key.to_owned())
        .role("slider")
        .label(label.to_owned())
        .size(width, TOUCH)
        .range_value(at as f64, 0.0, last as f64)
        .a11y_value(value)
        .child(line(0.0, t.control_track))
        .child(line(middle(at), t.text))
        .children((0..count).map(dot))
        .child(handle)
        .on_drag(move |s: &mut S, drag: &mut Drag, tx: &mut Tx| {
            let to = closest(drag.x, drag.w, count);
            if drag.phase != Phase::Up && to != at {
                dragged(s, to, tx);
            }
        })
        .on_step(move |s: &mut S, by: i32, tx: &mut Tx| {
            let to = at.saturating_add_signed(by.signum() as isize).min(last);
            if to != at {
                stepped(s, to, tx);
            }
        })
        .on_set_value(move |s: &mut S, to: f64, tx: &mut Tx| {
            set(s, (to.round().max(0.0) as usize).min(last), tx);
        });
    col().w(width).child(row().children(names)).child(bar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handle_goes_to_the_closest_stop() {
        for (x, stop) in [
            (-20.0, 0),
            (50.0, 0),
            (99.0, 0),
            (101.0, 1),
            (199.0, 1),
            (250.0, 2),
            (400.0, 2),
        ] {
            assert_eq!(closest(x, 300.0, 3), stop, "{x}");
        }
    }
}
