//! Photos on their way: a panel that floats above the inbox, and a page with all of them, which a tap
//! on the panel opens.

use pinhole_api::TicketState;
use pinhole_design::{
    BODY, CARD_RADIUS, MARGIN, NAME, Style, TOP_GAP, TextSize, Theme, empty, floating, icons::NEXT,
    page_title, raised, shortened, soft,
};
use rune::{Align, Color, El, ScrollSpec, SurfaceFit, Tx, col, el, icon, row, text};
use rune_kit::{Kit, Spinner};

use super::{ai, back, countdown, message_room, messages_about_photos, photo::expand, rising};
use crate::{
    ai::Ai,
    app::{State, Ui},
    batch::{Stage, View},
    cells::Cell,
    labels::count,
    review::Tab,
    worker::is_used_up,
};

/// Height of the panel with normal text, and the space above it.
const PANEL: f32 = 70.0;
/// Between the edge of the panel and its words.
const INSIDE: f32 = 14.0;
/// The sign on the panel that it opens a page, and the space before it.
const SIGN: f32 = 16.0;
const SIGN_GAP: f32 = 6.0;
/// The longest that the panel says while photos are on their way.
const LONGEST: &str = "No connection, 88 of 88 uploaded";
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
/// A photo on the page.
const LARGE: Look = Look {
    radius: 12.0,
    mark: 26.0,
    from_edge: 8.0,
    disc: 44.0,
};
const COLUMNS: usize = 2;
/// Width over height, as phones take photos when they are held upright.
const SHAPE: f32 = 3.0 / 4.0;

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

/// All photos that came together, large enough to see what is on them.
pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let mut page = col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .child(row().w_full().child(back(t, "uploads", Tab::Inbox.title())))
        .child(page_title(t, "Uploads"));

    if s.has_batch() {
        let stages = s.stages();
        let view = s.batch.view(&stages, s.copying(), s.progress);
        let mut grid = row().w_full().gap(8.0).equal_columns(COLUMNS);
        for (cell, stage) in &view.photos {
            grid = grid.child(large(s, ui, cell, *stage, view.sending));
        }
        for n in 0..view.copying {
            grid = grid.child(
                el().key(format!("large-copying-{n}"))
                    .w_full()
                    .aspect_ratio(SHAPE)
                    .radius(LARGE.radius)
                    .fill(t.control_track),
            );
        }
        page = page
            .child(
                col()
                    .key("uploads-progress")
                    .w_full()
                    .px(MARGIN)
                    .pb(6.0)
                    .gap(10.0)
                    .child(heading(s, ui, &view, ui.width - 2.0 * MARGIN, true))
                    .children(reason(s, &view).map(|words| soft(t, words)))
                    .child(bar(t, &view)),
            )
            .child(
                col()
                    .key("uploads-grid")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .child(
                        col()
                            .w_full()
                            .px(MARGIN)
                            .pb(MARGIN + message_room(ui))
                            .child(grid),
                    ),
            );
    } else {
        page = page.child(empty(t, None, "No photos are on their way."));
    }
    // The line above the photos says it itself while they wait.
    let says_offline = s.waiting_photos() > 0;
    el().w_full().h_full().child(page).child(
        col()
            .pin(Some(MARGIN), None, Some(MARGIN), Some(MARGIN))
            .gap(8.0)
            .child(messages_about_photos(s, ui, "uploads", !says_offline))
            .children(countdown(s, ui, "uploads")),
    )
}

/// A photo on the page. All of it can be seen, whatever its shape.
fn large(s: &State, ui: &Ui, cell: &Cell, stage: Stage, sending: f32) -> El {
    let photo = el()
        .key(format!("large-{}", cell.sha256))
        .label(format!("Photo, {}", stage.words()))
        .w_full()
        .aspect_ratio(SHAPE)
        .radius(LARGE.radius)
        .fill(ui.theme.control_track);
    let photo = match s.thumbnails.get(&cell.sha256) {
        Some(image) => photo.pixels_fit(image.pixels(), SurfaceFit::Fit),
        None => photo,
    };
    let sha256 = cell.sha256.clone();
    with_stage(&ui.theme, &ui.kit, photo, stage, sending, &LARGE)
        .child(expand(
            &ui.theme,
            &format!("full-{}", cell.sha256),
            &cell.sha256,
        ))
        .on_visible(move |s: &mut State, is_visible, _| {
            if is_visible {
                s.want_thumbnails([(sha256.clone(), None)]);
            }
        })
}

/// What the panel takes at the end of the list, which is `width` wide.
pub fn panel_room(s: &State, ui: &Ui, width: f32) -> f32 {
    let size = ui.theme.size;
    let grown = line_height(ui, width_inside(width)) - TextSize::NORMAL.line(BODY);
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

/// Width of the line that says what happens, on a panel that is `width` wide.
fn width_inside(width: f32) -> f32 {
    width - 2.0 * INSIDE - SIGN_GAP - SIGN
}

/// Height of the line that says what happens. With large text there is always room for a second line if that can
/// be necessary, because the words change while photos are sent and read.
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
/// shows none. A tap anywhere on it opens their page.
pub fn panel(s: &State, ui: &Ui, view: &View, width: f32) -> El {
    let t = &ui.theme;
    let heading = heading(s, ui, view, width_inside(width), false)
        .grow(1.0)
        .min_w(0.0);
    let progress = col()
        .key("uploads")
        .label(format!("Show uploads: {}", words(s, view)))
        .w_full()
        .py(13.0)
        .gap(10.0)
        .press_scale(0.99);
    let progress = opens_page(progress)
        .child(
            row()
                .w_full()
                .px(INSIDE)
                .gap(SIGN_GAP)
                .items_center()
                .child(heading)
                .child(icon(&NEXT, SIGN).color(t.text_secondary).opacity(0.6)),
        )
        .children(reason(s, view).map(|words| {
            let words = soft(t, words);
            let place = col().w_full().px(INSIDE).key("limit");
            if !t.size.is_large() {
                return place.child(words);
            }
            // On a small screen, the panel would cover the title.
            place
                .max_h(resting_height(ui))
                .scroll(ScrollSpec::default())
                .child(words)
        }))
        .child(col().w_full().px(INSIDE).child(bar(t, view)));
    // The offer has buttons of its own, so it is not inside the one that opens the page.
    raised(t, col().key("panel").w_full().radius(CARD_RADIUS))
        .transition(rising())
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

/// Without this, a tap would reach what is below the panel.
fn opens_page(panel: El) -> El {
    panel.on_press(|s: &mut State, tx: &mut Tx| s.open_uploads(tx))
}

/// What happens now.
fn words(s: &State, view: &View) -> String {
    if view.finished == view.total {
        view.result()
    } else if rests(s, view) {
        waiting(view.queued())
    } else {
        view.title(s.offline.is_some())
    }
}

/// What happens now, in a place that is `width` wide, and how many photos are ready if there is room.
fn heading(s: &State, ui: &Ui, view: &View, width: f32, says_ready: bool) -> El {
    let t = &ui.theme;
    let mut heading = row().w_full().justify_between().gap(8.0).child(shortened(
        t,
        text(words(s, view))
            .font(t.font(BODY))
            .color(t.text)
            .shrink(),
    ));
    if t.size.is_large() {
        heading = heading.h(line_height(ui, width));
    }
    let ready = view.finished - view.failed;
    if says_ready && ready > 0 && view.finished < view.total {
        heading = heading.child(
            text(format!("{ready} ready"))
                .font(t.font(BODY))
                .color(t.text_secondary),
        );
    }
    heading
}

/// How much is uploaded, and how much of that is finished.
fn bar(t: &Theme, view: &View) -> El {
    let (uploaded, finished) = view.progress();
    let part = |share: f32, color: Color| {
        el().pin_frac(Some(0.0), Some(0.0), Some(1.0 - share), Some(0.0))
            .radius(3.0)
            .fill(color)
    };
    el().key("uploads-bar")
        .w_full()
        .h(6.0)
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(t.control_track)
        .child(part(uploaded, t.text_secondary.alpha(0.55)))
        .child(part(finished, t.done))
}

/// Why the photos are not read, or what they need for it.
fn reason(s: &State, view: &View) -> Option<String> {
    if rests(s, view) {
        return waits_for_ai(s);
    }
    let is_waiting = is_all_there(view) && view.queued() > 0;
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

/// Whether nothing is uploaded or read right now.
fn is_all_there(view: &View) -> bool {
    view.uploaded == view.total && view.reading + view.finding == 0
}

/// The most that these words get when text is large. The rest can be scrolled to.
fn resting_height(ui: &Ui) -> f32 {
    (0.2 * ui.height).max(2.5 * ui.theme.size.line(BODY))
}

/// Whether the photos wait for nothing but the AI.
fn rests(s: &State, view: &View) -> bool {
    waits_for_ai(s).is_some() && is_all_there(view) && view.queued() > 0
}

fn waiting(photos: usize) -> String {
    format!(
        "{} wait{}",
        count(photos, "photo"),
        if photos == 1 { "s" } else { "" }
    )
}

/// A photo is dark until it is on the server, and has a tick once its result is known.
pub(super) fn with_stage(
    t: &Theme,
    kit: &Kit,
    photo: El,
    stage: Stage,
    sending: f32,
    look: &Look,
) -> El {
    let photo = photo.clip_rounded(look.radius);
    let cover = |top: f32, alpha: f32| {
        el().pin_frac(Some(0.0), Some(top), Some(0.0), Some(0.0))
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
        Stage::Waiting => photo.child(cover(0.0, 0.55)),
        // The photo appears from the top while it is sent.
        Stage::Sending => photo.child(cover(sending, 0.55)),
        Stage::Queued => photo.child(cover(0.0, 0.25)),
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
            photo.child(cover(0.0, 0.25).center().child(sign))
        }
        Stage::Done => photo.child(badge(t.done, "✓")),
        Stage::Failed => photo.child(badge(t.danger, "!")),
    }
}

/// Takes the panel's place for a moment.
pub fn good_news(t: &Theme, view: &View) -> El {
    let words = format!("✓ {}", view.result());
    let card = floating(
        row()
            .key("uploads-done")
            .label(format!("Show uploads: {}", view.result()))
            .w_full()
            .min_h(t.size.high(52.0, NAME))
            .px(12.0)
            .py(6.0)
            .center()
            .radius(CARD_RADIUS)
            .fill(t.done),
    );
    opens_page(card).transition(rising()).child(
        text(words)
            .font(t.font(NAME))
            .color(Color::WHITE)
            .align(Align::Center)
            .shrink()
            .min_w(0.0)
            .wrap(),
    )
}
