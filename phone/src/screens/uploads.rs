//! Photos on their way: a panel that floats above their walk, and a page with all of them, which a
//! tap on the panel opens.

use pinhole_api::TicketState;
use pinhole_design::{
    BODY, CARD_RADIUS, MARGIN, NAME, Style, TOP_GAP, TextSize, Theme, empty, floating, icons::NEXT,
    page_title, raised, shortened, soft,
};
use rune::{Align, Color, El, ScrollSpec, SurfaceFit, Tx, col, el, icon, row, text};
use rune_kit::Spinner;

use super::{back, countdown, first_time, message_room, messages_about_photos, rising, thumbnail};
use crate::{
    app::{State, Ui, preview_key},
    batch::{Stage, View},
    cells::{Cell, cells},
    labels::{count, walk_name},
    worker::is_used_up,
};

/// Room below the walk's list, so that the panel hides nothing for good. This is for normal text.
const PANEL: f32 = 150.0;
/// The panel is higher while it explains why photos wait.
const LIMIT: f32 = 72.0;
/// Between the edge of the panel and its words.
const INSIDE: f32 = 14.0;
/// The sign on the panel that it opens a page, and the space before it.
const SIGN: f32 = 16.0;
const SIGN_GAP: f32 = 6.0;
/// The longest that the panel says while photos are on their way.
const LONGEST: &str = "Waiting for the server, 88 of 88 uploaded";
const USED_UP: &str = "Your AI budget is used up. These photos stay here, and are read once whoever \
                       runs this server gives you more.";
/// For Android before version 14, which stops an app soon after it leaves the screen.
const KEEP_OPEN: &str = "Keep the app open until they are read.";
/// A photo on the panel.
const PREVIEW: Look = Look {
    radius: 8.0,
    mark: 16.0,
    from_edge: 2.0,
    disc: 0.0,
};
const PREVIEW_SIDE: f32 = 40.0;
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
struct Look {
    /// Corners of the photo.
    radius: f32,
    /// Size of the sign.
    mark: f32,
    from_edge: f32,
    /// Size of the dark disc behind the spinner, which is hard to see on white paper.
    disc: f32,
}

/// All photos that came together, large enough to see what is on them.
pub fn screen(s: &State, ui: &Ui, id: &str) -> El {
    let t = &ui.theme;
    let walk = s.walks.iter().find(|walk| walk.id == id);
    let photos = cells(s.photos(id), s.local(id));
    let captured =
        first_time(&photos).or_else(|| walk.and_then(|walk| walk.first_captured_local.as_deref()));
    let name = walk_name(walk.and_then(|walk| walk.title.as_deref()), captured);
    let mut page = col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .child(row().w_full().child(back(t, "uploads", &name)))
        .child(page_title(t, "Uploads", None));

    let stages = s.stages(id);
    let copying = s.picked.get(id).copied().unwrap_or(0);
    let batch = s.batches.get(id);
    let batch = batch.filter(|batch| !batch.is_empty() || copying > 0);
    if let Some(batch) = batch {
        let view = batch.view(&stages, copying, s.progress);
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
                    .child(heading(s, ui, &view, ui.width - 2.0 * MARGIN))
                    .children(reason(s, id, &view).map(|words| soft(t, words)))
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
    let says_offline = s.left_to_upload(id) > 0;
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
        .label(format!("Photo, {}", spoken(stage)))
        .w_full()
        .aspect_ratio(SHAPE)
        .radius(LARGE.radius)
        .fill(ui.theme.control_track);
    let photo = match s.thumbnails.get(&cell.sha256) {
        Some(image) => photo.pixels_fit(image.pixels(), SurfaceFit::Fit),
        None => photo,
    };
    with_stage(ui, photo, stage, sending, &LARGE)
}

/// What the signs on a photo say, for those who cannot see them.
fn spoken(stage: Stage) -> &'static str {
    match stage {
        Stage::Waiting => "waiting to be uploaded",
        Stage::Sending => "uploading",
        Stage::Queued => "waiting to be read",
        Stage::Reading => "being read",
        Stage::FindingPlace => "finding its place",
        Stage::Done => "ready",
        Stage::Failed => "could not be read",
    }
}

/// What the end of the walk's list needs so that the panel covers nothing for good.
pub fn panel_room(s: &State, ui: &Ui, id: &str) -> f32 {
    let size = ui.theme.size;
    let grown = line_height(ui, panel_width(ui)) - TextSize::NORMAL.line(BODY);
    let room = PANEL + grown.max(0.0);
    let words = if s.account.as_ref().is_some_and(is_used_up) {
        USED_UP
    } else if let Some(problem) = trouble(s, id) {
        problem
    } else if s.only_in_front {
        KEEP_OPEN
    } else {
        return room;
    };
    let more = size.more(words, BODY, ui.width - 2.0 * (MARGIN + INSIDE));
    room + LIMIT + more.min(resting_height(ui))
}

/// Width of the line on the panel that says what happens.
fn panel_width(ui: &Ui) -> f32 {
    ui.width - 2.0 * (MARGIN + INSIDE) - SIGN_GAP - SIGN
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

/// How far the photos on their way have come. A tap anywhere on it opens their page.
pub fn panel(s: &State, ui: &Ui, id: &str, view: &View) -> El {
    let t = &ui.theme;
    let mut previews = row().px(INSIDE).gap(6.0);
    for (cell, stage) in &view.photos {
        previews = previews.child(preview(s, ui, cell, *stage, view.sending));
    }
    for n in 0..view.copying {
        previews = previews.child(
            el().key(format!("copying-{n}"))
                .size(PREVIEW_SIDE, PREVIEW_SIDE)
                .radius(PREVIEW.radius)
                .fill(t.control_track),
        );
    }
    let heading = heading(s, ui, view, panel_width(ui)).grow(1.0).min_w(0.0);
    let card = raised(
        t,
        col()
            .key("uploads")
            .label(format!("Show uploads: {}", words(s, view)))
            .w_full()
            .py(13.0)
            .gap(10.0)
            .radius(CARD_RADIUS)
            .press_scale(0.99),
    );
    opens_page(card, id)
        .transition(rising())
        .child(
            row()
                .w_full()
                .px(INSIDE)
                .gap(SIGN_GAP)
                .items_center()
                .child(heading)
                .child(icon(&NEXT, SIGN).color(t.text_secondary).opacity(0.6)),
        )
        .children(reason(s, id, view).map(|words| {
            let words = soft(t, words);
            let place = col().w_full().px(INSIDE).key("limit");
            if !t.size.is_large() {
                return place.child(words);
            }
            // On a small screen, the panel would cover the tabs.
            place
                .max_h(resting_height(ui))
                .scroll(ScrollSpec::default())
                .child(words)
        }))
        .child(col().w_full().px(INSIDE).child(bar(t, view)))
        .child(
            el().key("uploads-photos")
                .w_full()
                .scroll_x()
                .scroll_margin(60.0)
                .child(previews),
        )
}

/// Without this, a tap would reach what is below the panel.
fn opens_page(panel: El, id: &str) -> El {
    let id = id.to_owned();
    panel.on_press(move |s: &mut State, tx: &mut Tx| s.open_uploads(&id, tx))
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

/// What happens now, in a place that is `width` wide, and how many photos are ready.
fn heading(s: &State, ui: &Ui, view: &View, width: f32) -> El {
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
    if ready > 0 && view.finished < view.total {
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
fn reason<'a>(s: &'a State, id: &str, view: &View) -> Option<&'a str> {
    if rests(s, view) {
        return Some(USED_UP);
    }
    let is_waiting = is_all_there(view) && view.queued() > 0;
    let keep_open = s.only_in_front && view.finished < view.total;
    trouble(s, id)
        .filter(|_| is_waiting)
        .or(keep_open.then_some(KEEP_OPEN))
}

/// What went wrong with a photo that will be tried again.
fn trouble<'a>(s: &'a State, id: &str) -> Option<&'a str> {
    let mut tickets = s.details.get(id)?.tickets.iter();
    tickets.find_map(|ticket| {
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

/// Whether the photos wait for nothing but more budget.
fn rests(s: &State, view: &View) -> bool {
    s.account.as_ref().is_some_and(is_used_up) && is_all_there(view) && view.queued() > 0
}

fn waiting(photos: usize) -> String {
    format!(
        "{} wait{}",
        count(photos, "photo"),
        if photos == 1 { "s" } else { "" }
    )
}

/// A small photo on the panel.
fn preview(s: &State, ui: &Ui, cell: &Cell, stage: Stage, sending: f32) -> El {
    let photo = thumbnail(s, &ui.theme, "up", cell, PREVIEW.radius);
    el().key(preview_key(&cell.sha256))
        .size(PREVIEW_SIDE, PREVIEW_SIDE)
        .child(with_stage(ui, photo, stage, sending, &PREVIEW))
}

/// A photo is dark until it is on the server, and has a tick once its result is known.
fn with_stage(ui: &Ui, photo: El, stage: Stage, sending: f32, look: &Look) -> El {
    let t = &ui.theme;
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
            let spinner = spinner.build(&ui.kit);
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
pub fn good_news(t: &Theme, id: &str, view: &View) -> El {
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
    opens_page(card, id).transition(rising()).child(
        text(words)
            .font(t.font(NAME))
            .color(Color::WHITE)
            .align(Align::Center)
            .shrink()
            .min_w(0.0)
            .wrap(),
    )
}
