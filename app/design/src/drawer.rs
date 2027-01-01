//! What comes up from the bottom of the screen: a drawer for anything, and one that asks for a
//! confirmation.

use std::rc::Rc;

use rune::{BackGestureEvent, Color, El, ScrollSpec, Transition, Tx, col, el, text};

use crate::{
    components::{button, filled, quiet_button, send_button, soft},
    sizes::{DRAWER_RADIUS, MARGIN},
    theme::{TITLE, Theme},
};

/// Slides in from below, and leaves the same way.
#[must_use]
pub fn rising() -> Transition {
    Transition::offset(0.0, 60.0).combined(Transition::opacity())
}

/// Lies behind something that is open and has `modal_trap`, down to `below` the page. A tap on it calls
/// `close`, and so does going back.
///
/// The modal could close itself, but does so when a finger comes down. That is also how the gesture for
/// going back begins, which would then leave the page as well.
pub(crate) fn beside<S: 'static>(
    key: &str,
    below: f32,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let close = Rc::new(close);
    let back = Rc::clone(&close);
    el().key(format!("{key}-away"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(-below))
        .modal_exempt(true)
        // Screen readers have the gesture for going back.
        .a11y_hidden()
        .on_press(move |s: &mut S, tx: &mut Tx| close(s, tx))
        .on_back_gesture(move |s: &mut S, event, tx: &mut Tx| {
            if matches!(event, BackGestureEvent::Committed) {
                back(s, tx);
            }
            true
        })
}

/// A drawer with any `content`, and everything else dark and out of reach, also for screen readers,
/// which call it by its `name`. A tap beside it calls `close`, and so does going back.
///
/// Both elements go at the end of a page that fills the screen down to Android's own buttons. `below`
/// is the height of those: the drawer reaches behind them, and its content stays above them.
#[must_use]
pub fn drawer<S: 'static>(
    t: &Theme,
    key: &str,
    below: f32,
    name: &str,
    close: impl Fn(&mut S, &mut Tx) + 'static,
    content: Vec<El>,
) -> Vec<El> {
    let [away, drawer] = clear_drawer(t, key, below, name, close, content);
    vec![away.fill(Color::BLACK.alpha(0.45)), drawer]
}

/// The same, but what is behind it stays bright, because the drawer changes it.
#[must_use]
pub fn clear_drawer<S: 'static>(
    t: &Theme,
    key: &str,
    below: f32,
    name: &str,
    close: impl Fn(&mut S, &mut Tx) + 'static,
    content: Vec<El>,
) -> [El; 2] {
    [
        beside(key, below, close),
        col()
            .key(key.to_owned())
            .label(name.to_owned())
            .modal_trap()
            .pin(Some(0.0), None, Some(0.0), Some(-below))
            .max_h_full()
            .px(MARGIN)
            .pt(22.0)
            .pb(MARGIN + below)
            .gap(12.0)
            .corners([DRAWER_RADIUS, DRAWER_RADIUS, 0.0, 0.0])
            .fill(t.raised)
            .shadow(0.0, 24.0, Color::BLACK.alpha(0.2))
            // A tap between its parts would otherwise go to what is behind it, and close it.
            .on_hover(|_: &mut S| {})
            .transition(rising())
            .children(content),
    ]
}

/// What confirming does, which decides the colour of the button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Nothing special.
    Plain,
    /// Something is sent to OpenStreetMap.
    Send,
    /// Something is lost for good.
    Destroy,
}

/// What a confirmation drawer says.
#[derive(Clone, Debug)]
pub struct Confirmation<'a> {
    pub title: &'a str,
    pub words: String,
    /// On the main button.
    pub confirm: &'a str,
    /// On the quiet button below it.
    pub cancel: &'a str,
    pub effect: Effect,
}

/// A drawer that asks before something happens. It has only words, one button to confirm and one to
/// cancel, with the keys "confirm" and "cancel". For anything else, there is `drawer`.
#[must_use]
pub fn confirmation<S: 'static>(
    t: &Theme,
    key: &str,
    below: f32,
    asked: Confirmation<'_>,
    confirm: impl Fn(&mut S, &mut Tx) + 'static,
    cancel: impl Fn(&mut S, &mut Tx) + 'static,
) -> Vec<El> {
    let cancel = Rc::new(cancel);
    let close = Rc::clone(&cancel);
    let yes = match asked.effect {
        Effect::Plain => button(t, "confirm", asked.confirm),
        Effect::Send => send_button(t, "confirm", asked.confirm),
        Effect::Destroy => filled(t, "confirm", asked.confirm, t.danger, t.on_color),
    };
    let title = text(asked.title.to_owned())
        .font(t.font(TITLE))
        .color(t.text);
    let content = vec![
        // The buttons stay on the screen, however much there is to read.
        col()
            .key(format!("{key}-words"))
            .w_full()
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(
                col()
                    .w_full()
                    .gap(12.0)
                    .child(title.w_full().wrap())
                    .child(soft(t, asked.words)),
            ),
        yes.on_press(confirm),
        quiet_button(t, "cancel", asked.cancel, t.text_secondary)
            .on_press(move |s: &mut S, tx: &mut Tx| cancel(s, tx)),
    ];
    drawer(
        t,
        key,
        below,
        asked.title,
        move |s: &mut S, tx: &mut Tx| close(s, tx),
        content,
    )
}
