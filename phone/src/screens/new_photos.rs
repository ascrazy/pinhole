//! New photos until they are read: a panel that floats above the inbox, and how each of them looks there.

use pinhole_api::TicketState;
use pinhole_design::{
    BODY, CARD_RADIUS, NAME, Style, TextSize, Theme, floating, raised, shortened, soft,
};
use rune::{Align, Color, El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Kit, Spinner};

use super::{ai, rising};
use crate::{
    ai::Ai,
    app::{State, Ui},
    batch::{Stage, View},
    labels::count,
    worker::is_used_up,
};

/// Height of the panel with normal text, and the space above it.
const PANEL: f32 = 70.0;
/// Between the edge of the panel and its words.
const INSIDE: f32 = 14.0;
/// The longest that the panel says while photos are on their way.
const LONGEST: &str = "No connection, 88 photos wait";
const USED_UP: &str = "Your AI budget is used up, so photos wait. To go on, sign in with ChatGPT on the page \
                       about your account.";
/// With a plan that comes second.
const USED_UP_BUT_PLAN: &str = "Your AI budget is used up, so photos wait. To go on, use ChatGPT first on the \
                                page about your account.";
const NO_AI: &str = "No AI is on, so photos wait. Turn one on, on the page about your account.";
/// For Android before version 14, which stops an app soon after it leaves the screen.
const KEEP_OPEN: &str = "Keep the app open until they are read.";
const OFFERED: &str = "Show progress when you leave the app";
/// The least height of the offer's buttons, the space around their words, and around both.
const OFFER: f32 = 48.0;
const OFFER_SIDE: f32 = 14.0;
const OFFER_TOP: f32 = 6.0;
const OFFER_EDGE: f32 = 8.0;

/// How the state of a photo is drawn on it.
pub(super) struct Look {
    /// Corners of the photo.
    pub radius: f32,
    /// Size of the sign.
    pub mark: f32,
    pub from_edge: f32,
    /// Size of the dark disc behind the spinner, which is hard to see on white paper.
    pub disc: f32,
}

/// What the panel takes at the end of the list, which is `width` wide.
pub fn panel_room(s: &State, ui: &Ui, width: f32) -> f32 {
    let size = ui.theme.size;
    let grown = line_height(ui, width - 2.0 * INSIDE) - TextSize::NORMAL.line(BODY);
    let room = PANEL + grown.max(0.0);
    let offered = if s.may_offer() {
        offer_height(ui, width)
    } else {
        0.0
    };
    let words = if let Some(words) = waits_for_ai(s) {
        words
    } else if let Some(problem) = trouble(s) {
        problem.into()
    } else if s.only_in_front {
        KEEP_OPEN.into()
    } else {
        return room + offered;
    };
    let more = size.height_of(&words, BODY, width - 2.0 * INSIDE);
    // The panel has one or the other.
    room + (10.0 + more.min(resting_height(ui))).max(offered)
}

/// Height of the line that says what happens. With large text there is always room for a second line if that can
/// be necessary, because the words change while photos are read.
fn line_height(ui: &Ui, width: f32) -> f32 {
    let size = ui.theme.size;
    let lines = if size.is_large() && size.width_of(LONGEST, BODY) > width {
        2.0
    } else {
        1.0
    };
    lines * size.line(BODY)
}

/// How far the photos on their way have come, `width` wide. The photos themselves are in the list, so it
/// shows none.
pub fn panel(s: &State, ui: &Ui, view: &View, width: f32) -> El {
    let t = &ui.theme;
    let progress = col()
        .w_full()
        .px(INSIDE)
        .py(13.0)
        .gap(10.0)
        .child(heading(s, ui, view, width - 2.0 * INSIDE))
        .children(reason(s, view).map(|words| {
            let words = soft(t, words);
            let place = col().w_full().key("limit");
            if !t.size.is_large() {
                return place.child(words);
            }
            // On a small screen, the panel would cover the title.
            place
                .max_h(resting_height(ui))
                .scroll(ScrollSpec::default())
                .child(words)
        }))
        .child(bar(t, view));
    // Without this, a tap would reach the photo below. It is no button to those who cannot see it.
    let shield = el()
        .key("panel-shield")
        .a11y_hidden()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(|_: &mut State| {});
    raised(t, col().key("panel").w_full().radius(CARD_RADIUS))
        .transition(rising())
        .child(shield)
        .child(progress)
        .children(offers(s, view).then(|| offer(t)))
}

/// Whether the panel offers to show the progress in a notification. Not while it has to say something
/// more important.
pub fn offers(s: &State, view: &View) -> bool {
    s.may_offer() && reason(s, view).is_none()
}

/// Android's own question only comes after a tap on this.
fn offer(t: &Theme) -> El {
    let button = |key: &str, label: &str, words: &str, color: Color| {
        el().key(key.to_owned())
            .label(label.to_owned())
            .min_h(t.size.high(OFFER, BODY))
            .px(OFFER_SIDE)
            .py(OFFER_TOP)
            .center()
            .press_scale(0.98)
            .child(
                text(words.to_owned())
                    .font(t.font(BODY))
                    .color(color)
                    .shrink()
                    .min_w(0.0)
                    .wrap(),
            )
    };
    let yes = button("offer-yes", OFFERED, OFFERED, t.text)
        .grow(1.0)
        .min_w(0.0)
        .radius(12.0)
        .fill(t.control_track)
        .on_press(|s: &mut State, tx: &mut Tx| s.accept_offer(tx));
    let no = button(
        "offer-no",
        "No, don't show progress",
        "No",
        t.text_secondary,
    )
    .on_press(|s: &mut State, tx: &mut Tx| s.decline_offer(tx));
    row()
        .key("offer")
        .w_full()
        .px(OFFER_EDGE)
        .pb(OFFER_EDGE)
        .items_center()
        .child(yes)
        .child(no)
}

/// How much higher the offer makes a panel that is `width` wide.
fn offer_height(ui: &Ui, width: f32) -> f32 {
    let size = ui.theme.size;
    let no = size.width_of("No", BODY) + 2.0 * OFFER_SIDE;
    let words = width - 2.0 * OFFER_EDGE - no - 2.0 * OFFER_SIDE;
    let words = size.height_of(OFFERED, BODY, words) + 2.0 * OFFER_TOP;
    words.max(size.high(OFFER, BODY)) + OFFER_EDGE
}

/// What happens now.
fn words(s: &State, view: &View) -> String {
    if rests(s, view) {
        waiting(view.queued())
    } else {
        view.title(s.offline.is_some())
    }
}

/// What happens now, in a place that is `width` wide.
fn heading(s: &State, ui: &Ui, view: &View, width: f32) -> El {
    let t = &ui.theme;
    let words = text(words(s, view)).font(t.font(BODY)).color(t.text);
    let heading = row().w_full().child(shortened(t, words.shrink()));
    if t.size.is_large() {
        heading.h(line_height(ui, width))
    } else {
        heading
    }
}

/// How much is read, and how much of that is finished.
fn bar(t: &Theme, view: &View) -> El {
    let (read, finished) = view.progress();
    let part = |share: f32, color: Color| {
        el().pin_frac(Some(0.0), Some(0.0), Some(1.0 - share), Some(0.0))
            .radius(3.0)
            .fill(color)
    };
    el().key("panel-bar")
        .role("progressbar")
        .label(format!(
            "{} of {} ready",
            view.finished - view.failed,
            count(view.total, "photo")
        ))
        .range_value(f64::from(finished), 0.0, 1.0)
        .w_full()
        .h(6.0)
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(t.control_track)
        .child(part(read, t.text_secondary.alpha(0.55)))
        .child(part(finished, t.done))
}

/// Why the photos are not read, or what they need for it.
fn reason(s: &State, view: &View) -> Option<String> {
    if rests(s, view) {
        return waits_for_ai(s);
    }
    let is_waiting = is_at_rest(view) && view.queued() > 0;
    let keep_open = s.only_in_front && view.finished < view.total;
    trouble(s)
        .filter(|_| is_waiting)
        .or(keep_open.then_some(KEEP_OPEN))
        .map(str::to_owned)
}

/// Why no AI can read photos for this mapper right now.
fn waits_for_ai(s: &State) -> Option<String> {
    let plan = s.plan.plan.as_ref();
    match s.used_ai() {
        None => Some(NO_AI.into()),
        Some(Ai::ChatGpt) => plan.and_then(ai::why),
        Some(Ai::Pinhole) => {
            s.account.as_ref().filter(|account| is_used_up(account))?;
            let words = if plan.is_some() {
                USED_UP_BUT_PLAN
            } else {
                USED_UP
            };
            Some(words.into())
        }
    }
}

/// What went wrong with a photo that will be tried again.
fn trouble(s: &State) -> Option<&str> {
    s.all_tickets().find_map(|ticket| {
        let problem = ticket.problem.as_deref()?;
        (ticket.state == TicketState::Working && !ticket.stuck).then_some(problem)
    })
}

/// Whether nothing is copied or read right now.
fn is_at_rest(view: &View) -> bool {
    view.copying + view.reading + view.finding == 0
}

/// The most that these words get when text is large. The rest can be scrolled to.
fn resting_height(ui: &Ui) -> f32 {
    (0.2 * ui.height).max(2.5 * ui.theme.size.line(BODY))
}

/// Whether the photos wait for nothing but the AI.
fn rests(s: &State, view: &View) -> bool {
    waits_for_ai(s).is_some() && is_at_rest(view) && view.queued() > 0
}

fn waiting(photos: usize) -> String {
    format!(
        "{} wait{}",
        count(photos, "photo"),
        if photos == 1 { "s" } else { "" }
    )
}

/// A photo is dark until something happens with it, and has a tick once its result is known.
pub(super) fn with_stage(t: &Theme, kit: &Kit, photo: El, stage: Stage, look: &Look) -> El {
    let photo = photo.clip_rounded(look.radius);
    let cover = |alpha: f32| {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(alpha))
    };
    let badge = |color: Color, words: &str| {
        let font = Style::new(look.mark * 0.8, 500.0).fixed();
        el().pin(None, None, Some(look.from_edge), Some(look.from_edge))
            .size(look.mark, look.mark)
            .radius(look.mark / 2.0)
            .center()
            .fill(color)
            .child(text(words.to_owned()).font(font).color(Color::WHITE))
    };
    match stage {
        Stage::Queued | Stage::Elsewhere => photo.child(cover(0.55)),
        Stage::Reading | Stage::FindingPlace => {
            let spinner = Spinner::new().size(look.mark).color(Color::WHITE);
            let disc = el()
                .size(look.disc, look.disc)
                .radius(look.disc / 2.0)
                .center()
                .fill(Color::BLACK.alpha(0.5));
            let spinner = spinner.build(kit);
            let sign = if look.disc > 0.0 {
                disc.child(spinner)
            } else {
                spinner
            };
            photo.child(cover(0.25).center().child(sign))
        }
        Stage::Done => photo.child(badge(t.done, "✓")),
        Stage::Failed => photo.child(badge(t.danger, "!")),
    }
}

/// Takes the panel's place for a moment. A tap hides it at once.
pub fn good_news(t: &Theme, view: &View) -> El {
    let words = format!("✓ {}", view.result());
    let card = floating(
        row()
            .key("photos-ready")
            .label(format!("Hide: {}", view.result()))
            .w_full()
            .min_h(t.size.high(52.0, NAME))
            .px(12.0)
            .py(6.0)
            .center()
            .radius(CARD_RADIUS)
            .fill(t.done),
    );
    let card = card.on_press(|s: &mut State, tx: &mut Tx| s.hide_good_news(tx));
    card.transition(rising()).child(
        text(words)
            .font(t.font(NAME))
            .color(Color::WHITE)
            .align(Align::Center)
            .shrink()
            .min_w(0.0)
            .wrap(),
    )
}
