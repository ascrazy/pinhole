//! New photos until they are read: a panel that floats above the inbox, and how each of them looks there.

use pinhole_core::data::TicketState;
use pinhole_design::{
    BODY, CARD_RADIUS, CHOSEN, COMPACT_HEIGHT, INNER_RADIUS, NAME, SMALL, Style, TITLE, TextSize,
    Theme, breaking, button, drawer, floating, half, half_of,
    icons::{CLOCK, ERROR, PLUS},
    raised, shortened, soft,
};
use rune::{Align, Color, El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Kit, Spinner};

use super::{ai, rising};
use crate::{
    ai::Ai,
    app::{Ask, State, Ui, pick},
    batch::{Stage, View},
    chatgpt::Stop,
    labels::{count, left_out},
    sign::Pause,
};

/// Height of the panel with normal text, and the space above it.
const PANEL: f32 = 70.0;
/// Between the edge of the panel and its words.
const INSIDE: f32 = 14.0;
/// The longest that the panel says while photos are on their way.
const LONGEST: &str = "No connection, 88 photos wait";
/// For Android before version 14, which stops an app soon after it leaves the screen.
const KEEP_OPEN: &str = "Keep the app open until they are read.";
const OFFERED: &str = "Show progress when you leave the app";
/// The least height of the offer's buttons, the space around their words, and around both.
const OFFER: f32 = 48.0;
const OFFER_SIDE: f32 = 14.0;
const OFFER_TOP: f32 = 6.0;
const OFFER_EDGE: f32 = 8.0;

/// The line about photos that were left out.
const LEFT_OUT: f32 = 40.0;
const SIGN: f32 = 17.0;
const LEFT_OUT_GAP: f32 = 8.0;
const WHY: &str = "Why?";
/// Above and below what the panel says while the AI is paused.
const PAUSED_EDGE: f32 = 14.0;
/// The button for more photos while others wait, and the space beside it.
const MORE: f32 = 44.0;
const MORE_EDGE: f32 = 9.0;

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
    if let Some(pause) = shown_pause(s) {
        let words = size.height_of(&ai::pause_words(&pause), BODY, width - 2.0 * INSIDE);
        let buttons = size.high(COMPACT_HEIGHT, BODY);
        let left_out = if s.left_out.photos > 0 {
            left_out_height(s, ui, width)
        } else {
            0.0
        };
        // With large text, the two can be below each other.
        let rows = if size.is_large() { 2.0 } else { 1.0 };
        let words = words.min(resting_height(ui));
        return 2.0 * PAUSED_EDGE
            + size.line(CHOSEN)
            + 4.0
            + words
            + 12.0
            + rows * (buttons + 8.0)
            + left_out;
    }
    let words_width = words_width(s, width);
    let grown = line_height(ui, words_width) - TextSize::NORMAL.line(BODY);
    let mut room = PANEL + grown.max(0.0);
    if s.left_out.photos > 0 {
        room += left_out_height(s, ui, width);
    }
    let offered = if s.may_offer() && s.left_out.photos == 0 {
        offer_height(ui, width)
    } else {
        0.0
    };
    let words = if let Some(words) = unreachable(s) {
        words
    } else if let Some(problem) = trouble(s) {
        problem.into()
    } else if s.only_in_front {
        KEEP_OPEN.into()
    } else {
        return room + offered;
    };
    let more = size.height_of(&words, BODY, words_width);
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
    if let Some(pause) = shown_pause(s) {
        return paused(s, ui, view, &pause, width);
    }
    let is_finished = s.is_batch_finished();
    let progress = col()
        .grow(1.0)
        .min_w(0.0)
        .px(INSIDE)
        .py(13.0)
        .gap(10.0)
        .child(heading(s, ui, view, words_width(s, width)))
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
        .children((view.total > 0).then(|| bar(t, view)));
    // While they wait, which can take days, others can be added. The button for that is not on the page then.
    let more = can_add_more(s).then(|| {
        el().key("add-more")
            .label("Add photos")
            .size(MORE, MORE)
            .mr(MORE_EDGE)
            .radius(MORE / 2.0)
            .center()
            .fill(t.text)
            .press_scale(0.94)
            .child(icon(&PLUS, 20.0).color(t.bg))
            .on_press(|_: &mut State, tx: &mut Tx| pick(tx))
    });
    // Without this, a tap would reach the photo below. It is no button to those who cannot see it.
    let shield = el()
        .key("panel-shield")
        .a11y_hidden()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if is_finished {
                s.hide_good_news(tx);
            }
        });
    raised(t, col().key("panel").w_full().radius(CARD_RADIUS))
        .transition(rising())
        .child(shield)
        .child(row().w_full().items_center().child(progress).children(more))
        .children((s.left_out.photos > 0).then(|| left_out_line(s, ui, width)))
        .children(offers(s, view).then(|| offer(t)))
}

/// What the panel says while the AI reads nothing: why, and what the mapper can do. It stays until they know.
fn paused(s: &State, ui: &Ui, view: &View, pause: &Pause, width: f32) -> El {
    let t = &ui.theme;
    let words = |words: String, style: Style| text(words).font(t.font(style)).w_full().wrap();
    let why = col()
        .key("limit")
        .w_full()
        .child(soft(t, ai::pause_words(pause)));
    let why = if t.size.is_large() {
        why.max_h(resting_height(ui)).scroll(ScrollSpec::default())
    } else {
        why
    };
    let way = ai::way_on(s, pause).map(|way| {
        half_of(t, "pause-way", way, t.bg)
            .fill(t.text)
            .on_press(|s: &mut State| s.leave_pause(None))
    });
    let known = half(t, "pause-ok", "OK")
        .fill(t.control_track)
        .on_press(|s: &mut State, tx: &mut Tx| s.accept_pause(tx));
    let buttons = breaking(t, row()).w_full().gap(8.0).pt(8.0);
    let content = col()
        .w_full()
        .px(INSIDE)
        .py(PAUSED_EDGE)
        .gap(4.0)
        .child(words(paused_title(view, pause), CHOSEN).color(t.text))
        .child(why)
        .child(buttons.child(known).children(way));
    // A tap beside the buttons would reach the photo below.
    let shield = el()
        .key("panel-shield")
        .a11y_hidden()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(|_: &mut State| {});
    raised(t, col().key("panel").w_full().radius(CARD_RADIUS))
        .transition(rising())
        .child(shield)
        .child(content)
        .children((s.left_out.photos > 0).then(|| left_out_line(s, ui, width)))
}

fn paused_title(view: &View, pause: &Pause) -> String {
    let left = view.paused;
    let read = view.total - left - view.failed;
    match pause {
        Pause::Plan(stop) if ai::until(*stop).is_some() => {
            let time = ai::until(*stop).unwrap_or_default();
            format!("{} until about {time}", waiting(left))
        }
        Pause::Plan(Stop::Limit { .. }) | Pause::Trouble(_) => waiting(left),
        _ if read > 0 => format!("{} read, {left} not", count(read, "photo")),
        _ => format!("{} not read", count(left, "photo")),
    }
}

/// Why nothing goes on, once nothing is left that does, and if the mapper has not accepted it yet.
fn shown_pause(s: &State) -> Option<Pause> {
    let pause = s.pause()?;
    let stages = s.stages();
    let view = s.batch.view(&stages, s.copying());
    let is_known = s.batch.accepted.as_ref() == Some(&pause);
    (is_at_rest(&view) && view.queued() == 0 && view.paused > 0 && !is_known).then_some(pause)
}

/// Whether the panel offers to show the progress in a notification. Not while it has to say something
/// more important.
pub fn offers(s: &State, view: &View) -> bool {
    let says_more = reason(s, view).is_some() || shown_pause(s).is_some();
    s.may_offer() && s.left_out.photos == 0 && !says_more
}

/// Whether all photos wait for something that can take long, so that nothing goes on.
fn can_add_more(s: &State) -> bool {
    let stages = s.stages();
    let view = s.batch.view(&stages, s.copying());
    let waits = s.offline.is_some() || unreachable(s).is_some();
    waits && is_at_rest(&view) && view.queued() > 0
}

/// What the words on a panel that is `width` wide have.
fn words_width(s: &State, width: f32) -> f32 {
    let more = if can_add_more(s) {
        MORE + MORE_EDGE
    } else {
        0.0
    };
    width - 2.0 * INSIDE - more
}

fn left_out_words(s: &State) -> String {
    format!("{} left out, without a location", s.left_out.photos)
}

fn left_out_height(s: &State, ui: &Ui, width: f32) -> f32 {
    let size = ui.theme.size;
    let why = size.width_of(WHY, SMALL);
    let words = width - 2.0 * INSIDE - SIGN - why - 2.0 * LEFT_OUT_GAP;
    let words = size.height_of(&left_out_words(s), SMALL, words);
    LEFT_OUT.max(words + 12.0)
}

/// How many photos of this batch have no location. A tap says why that matters.
fn left_out_line(s: &State, ui: &Ui, width: f32) -> El {
    let t = &ui.theme;
    let words = left_out_words(s);
    row()
        .key("left-out")
        .label(format!("{words}. {WHY}"))
        .w_full()
        .h(left_out_height(s, ui, width))
        .px(INSIDE)
        .pb(6.0)
        .gap(LEFT_OUT_GAP)
        .items_center()
        .press_scale(0.99)
        .child(icon(&ERROR, SIGN).color(t.danger))
        .child(
            text(words)
                .font(t.font(SMALL))
                .color(t.text_secondary)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
        .child(text(WHY).font(t.font(SMALL)).color(t.text))
        .on_press(|s: &mut State| s.ask(Ask::LeftOut))
}

/// Why photos were left out, and what helps.
pub(super) fn why_left_out(s: &State, ui: &Ui) -> Vec<El> {
    let t = &ui.theme;
    let (title, words) = left_out(s.left_out);
    let head = text(title.clone()).font(t.font(TITLE)).color(t.text);
    let content = vec![
        head.w_full().wrap(),
        soft(t, words),
        button(t, "confirm", "OK")
            .on_press(|s: &mut State, tx: &mut Tx| s.confirm(&Ask::LeftOut, tx)),
    ];
    let close = |s: &mut State, tx: &mut Tx| s.decline(tx);
    drawer(t, "why-left-out", ui.bottom, &title, close, content)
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
        .radius(INNER_RADIUS)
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
    if s.is_batch_finished() {
        let tick = if view.total > view.failed { "✓ " } else { "" };
        format!("{tick}{}", view.result())
    } else if rests(s, view) {
        waiting(view.queued())
    } else {
        view.title(s.offline.is_some() && !s.is_only_example())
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
        return unreachable(s);
    }
    let is_waiting = is_at_rest(view) && view.queued() > 0;
    let keep_open = s.only_in_front && view.finished < view.total;
    trouble(s)
        .filter(|_| is_waiting)
        .or(keep_open.then_some(KEEP_OPEN))
        .map(str::to_owned)
}

/// What the panel says if OpenAI cannot be reached. That usually ends soon, so photos stay in line.
fn unreachable(s: &State) -> Option<String> {
    let plan = s.plan.plan.as_ref()?;
    (s.used_ai() == Some(Ai::ChatGpt) && plan.stop.is_none())
        .then(|| ai::why(plan))
        .flatten()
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
    unreachable(s).is_some() && is_at_rest(view) && view.queued() > 0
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
        Stage::Paused => photo,
        // The mapper asked for it.
        Stage::Next => {
            let sign = icon(&CLOCK, look.mark).color(Color::WHITE);
            photo.child(cover(0.55).center().child(sign))
        }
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
