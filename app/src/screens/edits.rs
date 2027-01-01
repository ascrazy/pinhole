//! What the mapper has changed on OpenStreetMap: a list of all edits, and each one in detail. To mappers, they
//! are called changesets, as on OpenStreetMap.

use std::borrow::Cow;

use pinhole_core::data::{Deed, Edit, EditDetail, EditedObject, ObjectType, kinds};
use pinhole_design::{
    Alert, BODY, CARD_RADIUS, MARGIN, NAME, SMALL, TITLE, TOP_GAP, Theme, alert, breaking, button,
    empty,
    icons::{EXPAND, LOGO, PENCIL},
    link_row, map_tool, menu_item, middle, page_title, paper, shortened, small, soft,
};
use rune::{
    Color, Drag, El, GesturePhase, GrowthSpec, MagnifyEvent, ScrollSpec, Tx, col, el, icon, row,
    text,
};
use rune_kit::Spinner;

use super::{
    back, dots,
    map::{EDGE as EDGE_OF_MAP, behind_clock, below_top, credit, round_back, squares},
    menu, message_room, messages,
    summary::{self, EDGE, mark},
    waiting, waiting_page,
};
use crate::{
    app::{APP_NAME, Menu, State, Ui},
    details::published,
    edits::{AHEAD, Line, MAP_HEIGHT, MAP_SIDE},
    labels::{clock, count},
    map::View,
};

/// Side of the picture beside an edit.
const SIGN: f32 = 36.0;
/// Side of the mark that says what happened to an object.
const MARK: f32 = 24.0;
/// Side of the picture of the app, in a line of text.
const BADGE: f32 = 20.0;
/// About the height of a line of the list, with normal text.
const ROW: f32 = 76.0;

/// Whether this app made an edit, as a picture: the app's own one, or a grey pencil.
fn sign(t: &Theme, edit: &Edit, side: f32) -> El {
    if edit.by_pinhole {
        return icon(&LOGO, side);
    }
    el().size(side, side)
        .radius(side / 2.0)
        .center()
        .fill(t.control_track)
        .child(icon(&PENCIL, side * 0.5).color(t.text_secondary))
}

/// The name of the app that an edit was made with, without its version.
fn app_name(edit: &Edit) -> Option<String> {
    if edit.by_pinhole {
        return Some(APP_NAME.into());
    }
    let words = edit.made_with.as_ref()?.split([' ', '/']);
    let is_name = |word: &&str| !word.starts_with(|c: char| c.is_ascii_digit() || c == '(');
    let name: Vec<_> = words.take_while(is_name).collect();
    (!name.is_empty()).then(|| name.join(" "))
}

fn comment(edit: &Edit) -> &str {
    edit.comment.as_deref().unwrap_or("Without a comment")
}

pub fn list(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let log = &s.log;
    let content = if !log.edits.is_empty() {
        lines(s, ui)
    } else if let Some(why) = &log.trouble {
        let again = button(t, "retry-edits", "Try again");
        middle(t)
            .px(16.0)
            .gap(12.0)
            .child(alert(t, Alert::Error, why))
            .child(again.on_press(|s: &mut State| s.retry_edits()))
            .key("edits-trouble")
    } else if log.is_known {
        empty(t, None, "What you change on OpenStreetMap appears here.").key("no-edits")
    } else {
        let later = "Your changesets appear here once there is a connection.";
        waiting_page(s, ui, "Loading your changesets…", later).key("edits-loading")
    };
    let page = col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .child(row().w_full().child(back(t, "edits", "Settings")))
        .child(page_title(t, "My changesets"))
        .child(content);
    with_messages(s, ui, "edits", page)
}

fn with_messages(s: &State, ui: &Ui, name: &str, page: El) -> El {
    el().w_full().h_full().child(page).child(
        col()
            .pin(Some(MARGIN), None, Some(MARGIN), Some(MARGIN))
            .child(messages(s, ui, name, true)),
    )
}

fn line_key(s: &State, n: usize) -> Cow<'_, str> {
    match &s.log.lines[n] {
        Line::Day(day) => format!("day-{day}").into(),
        Line::Edit(n) => format!("edit-{}", s.log.edits[*n].id).into(),
        Line::More => "more-edits".into(),
    }
}

/// Only the lines around the screen are built, however long the list is.
fn lines(s: &State, ui: &Ui) -> El {
    let (t, kit) = (ui.theme, ui.kit.clone());
    let line = move |s: &State, n: usize| match &s.log.lines[n] {
        Line::Day(day) => col().w_full().pt(12.0).pb(2.0).child(
            text(day.clone())
                .font(t.font(SMALL))
                .color(t.text_secondary),
        ),
        Line::Edit(n) => entry(&t, &s.log.edits[*n]),
        Line::More => match &s.log.trouble {
            Some(why) => {
                let again = button(&t, "retry-edits", "Try again");
                col()
                    .w_full()
                    .py(12.0)
                    .gap(12.0)
                    .child(alert(&t, Alert::Error, why.clone()))
                    .child(again.on_press(|s: &mut State| s.retry_edits()))
            }
            None => {
                let spinner = Spinner::new().size(20.0).color(t.text_secondary);
                row().w_full().h(64.0).center().child(spinner.build(&kit))
            }
        },
    };
    let row_height = t.size.high(t.size.high(ROW, BODY), SMALL);
    let list = col()
        .key("edits")
        .w_full()
        .px(16.0)
        .pb(MARGIN + message_room(ui))
        .gap(8.0)
        .growth(GrowthSpec::default())
        .virtual_rows(s.log.lines.len(), row_height, line_key, line);
    col()
        .key("edits-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .on_scroll_tail_gap(AHEAD, |s: &mut State, is_far| s.reach_end(!is_far))
        .child(list)
}

fn entry(t: &Theme, edit: &Edit) -> El {
    let time = clock(&edit.created_at).map(|time| time.format("%H:%M").to_string());
    let about = [
        time,
        app_name(edit),
        (edit.change_count > 1).then(|| count(edit.change_count as usize, "object")),
    ];
    let about = about.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let color = if edit.comment.is_some() {
        t.text
    } else {
        t.text_secondary
    };
    let words = col()
        .gap(3.0)
        .child(
            text(comment(edit).to_owned())
                .font(t.font(BODY))
                .color(color)
                .w_full()
                .wrap()
                .max_lines(if t.size.is_large() { 3 } else { 2 }),
        )
        .child(shortened(
            t,
            text(about.clone())
                .font(t.font(SMALL))
                .color(t.text_secondary)
                .w_full(),
        ));
    let id = edit.id;
    let label = format!("{}, {about}", comment(edit));
    let picture = Some(sign(t, edit, SIGN));
    link_row(t, &format!("edit-{id}"), label, picture, words)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_edit(id, tx))
}

pub fn detail(s: &State, ui: &Ui, id: i64) -> El {
    let t = &ui.theme;
    let Some(edit) = s.log.edit(id) else {
        return el();
    };
    let detail = s.log.detail(id);
    let known = detail.and_then(Result::ok);
    let content = col()
        .w_full()
        .px(MAP_SIDE)
        .pb(MARGIN + message_room(ui))
        .gap(12.0)
        .children(map(s, ui, edit, known))
        .child(about(t, edit))
        .children(match detail {
            Some(Ok(detail)) => changes(t, detail),
            Some(Err(why)) => {
                let again = button(t, "retry-edit", "Try again");
                vec![
                    alert(t, Alert::Error, why),
                    again.on_press(move |s: &mut State| s.retry_edit(id)),
                ]
            }
            None => vec![
                waiting(
                    s,
                    ui,
                    "Looking up what changed…",
                    "What changed appears here once there is a connection.",
                )
                .key("edit-loading")
                .py(12.0),
            ],
        });
    let page = col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .child(
            row()
                .w_full()
                .justify_between()
                .pr(8.0)
                .child(back(t, "edit", "Changesets"))
                .child(dots(t, "edit-menu", Menu::Edit)),
        )
        .child(
            col()
                .key(format!("edit-content-{id}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(content),
        )
        .on_layout(move |s: &mut State, [_, _, width, _]| s.show_edit_map(id, width));
    with_messages(s, ui, "edit", page).children(more(s, ui, edit))
}

/// The menu of an edit, below its button.
fn more(s: &State, ui: &Ui, edit: &Edit) -> Vec<El> {
    if s.menu != Some(Menu::Edit) {
        return Vec::new();
    }
    let t = &ui.theme;
    let mut items = Vec::new();
    if edit.source.is_some() {
        let id = edit.id;
        let source = menu_item(t, "open-source", &format!("See it in {APP_NAME}"), t.text);
        items.push(source.on_press(move |s: &mut State, tx: &mut Tx| s.open_source(id, tx)));
    }
    let url = edit.url.clone();
    let public = menu_item(t, "open-edit", "See it on OpenStreetMap", t.text);
    items.push(public.on_press(move |s: &mut State, tx: &mut Tx| {
        s.menu = None;
        s.browse(&url, tx);
    }));
    menu(ui, items)
}

/// What the edit is about, and in one line when it was made and with which app.
fn about(t: &Theme, edit: &Edit) -> El {
    let when = clock(&edit.created_at).map(|time| time.format("%a, %-d %b %Y, %H:%M").to_string());
    let app = app_name(edit).unwrap_or_else(|| "Unknown app".into());
    let app = row()
        .key("made-with")
        .label(format!("Made with {app}"))
        .gap(6.0)
        .items_center()
        .min_w(0.0)
        .shrink()
        .child(sign(t, edit, BADGE))
        .child(
            text(app)
                .font(t.font(BODY))
                .color(t.text_secondary)
                .shrink()
                .truncate(),
        );
    let when = when.map(|when| text(when).font(t.font(BODY)).color(t.text_secondary));
    col()
        .w_full()
        .gap(8.0)
        .py(4.0)
        .child(
            text(comment(edit).to_owned())
                .font(t.font(TITLE))
                .color(t.text)
                .w_full()
                .wrap(),
        )
        .child(
            breaking(t, row())
                .w_full()
                .gap(12.0)
                .items_center()
                .children(when)
                .child(app),
        )
}

/// The part of the map that the edit touched, with a way to the whole screen.
fn map(s: &State, ui: &Ui, edit: &Edit, detail: Option<&EditDetail>) -> Option<El> {
    let (view, size) = State::edit_map(edit, ui.width)?;
    let id = edit.id;
    // In the same corner as on the map below a photo.
    let expand = map_tool(&ui.theme, "expand-edit-map", "Full map", &EXPAND, false)
        .pin(Some(EDGE_OF_MAP), None, None, Some(EDGE_OF_MAP))
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_edit_map(id, tx));
    let map = el()
        .key("edit-map")
        .label("Map")
        .w_full()
        .h(MAP_HEIGHT)
        .clip_rounded(CARD_RADIUS)
        .radius(CARD_RADIUS)
        .fill(paper())
        .children(drawn(s, &ui.theme, &view, size, edit, detail))
        .child(expand)
        .child(credit(ui.theme.size));
    Some(map)
}

/// The same map on the whole screen, where fingers move it.
pub fn full_map(s: &State, ui: &Ui, id: i64) -> El {
    let t = &ui.theme;
    let Some(edit) = s.log.edit(id) else {
        return el();
    };
    let detail = s.log.detail(id).and_then(Result::ok);
    let covered = ui.top + below_top(t.size);
    let map = el()
        .key("edit-full-map")
        .label("Map")
        .w_full()
        .h_full()
        .clip_rounded(0.0)
        .fill(paper())
        .on_layout(move |s: &mut State, [_, _, w, h]| s.size_edit_map(id, (w, h), covered))
        .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            if s.drag_map(drag, tx) && drag.clicks == 2 {
                s.come_closer((drag.x, drag.y));
            }
        })
        .on_magnify(|s: &mut State, pinch: MagnifyEvent, _: &mut Tx| {
            let is_over = pinch.phase == GesturePhase::Ended;
            s.pinch_map((!is_over).then_some((pinch.x, pinch.y)), pinch.delta);
            true
        })
        .children(drawn(s, t, &s.map, s.map_size, edit, detail))
        .child(credit(t.size));
    el().w_full()
        .h_full()
        .child(map)
        .child(behind_clock(ui))
        .child(
            round_back(t, "edit-map-back", "Back to the changeset")
                .absolute(EDGE_OF_MAP, ui.top + 6.0),
        )
        .child(
            col()
                .pin(Some(EDGE_OF_MAP), Some(covered), Some(EDGE_OF_MAP), None)
                .child(messages(s, ui, "edit-map", true)),
        )
}

/// The map itself, the area that the edit touched, and a mark on each point.
fn drawn(
    s: &State,
    t: &Theme,
    view: &View,
    size: (f32, f32),
    edit: &Edit,
    detail: Option<&EditDetail>,
) -> Vec<El> {
    /// A smaller area is a point, or hides behind its mark.
    const VISIBLE: f32 = 30.0;
    let mut all = squares(s, view, size);
    if let Some(bounds) = edit.bounds {
        let corner = |lat, lon| view.position(size, pinhole_core::data::Location { lat, lon });
        let (left, top) = corner(bounds.north, bounds.west);
        let (right, bottom) = corner(bounds.south, bounds.east);
        if (right - left).max(bottom - top) > VISIBLE {
            // Close up, most of a large area is far outside of the screen.
            let cut = |from: f32, to: f32, length: f32| {
                // A straight line has an area as well.
                let more = (8.0 - (to - from)).max(0.0) / 2.0;
                let on = |at: f32| at.clamp(-MARK, length + MARK);
                (on(from - more), on(to + more))
            };
            let ((left, right), (top, bottom)) =
                (cut(left, right, size.0), cut(top, bottom, size.1));
            all.push(
                el().absolute(left, top)
                    .size(right - left, bottom - top)
                    .radius(6.0)
                    .fill(t.action.alpha(0.1))
                    .border(2.0, t.action.alpha(0.7)),
            );
        }
    }
    let objects = detail.map_or(&[][..], |detail| &detail.objects);
    // The first ones are the most important ones, so they lie on top.
    all.extend(objects.iter().rev().filter_map(|object| {
        let (x, y) = view.position(size, object.location?);
        let on = |at: f32, length: f32| (-MARK..length + MARK).contains(&at);
        (on(x, size.0) && on(y, size.1)).then(|| {
            mark(t, object.deed, MARK)
                .absolute(x - MARK / 2.0, y - MARK / 2.0)
                .border(2.0, Color::WHITE)
                .shadow(1.0, 4.0, Color::BLACK.alpha(0.35))
        })
    }));
    all
}

fn changes(t: &Theme, detail: &EditDetail) -> Vec<El> {
    let mut all: Vec<_> = detail.objects.iter().map(|each| object(t, each)).collect();
    let mut rest = Vec::new();
    if detail.bare_points > 0 {
        let points = count(detail.bare_points as usize, "point");
        rest.push(format!("{points} of lines and areas"));
    }
    if detail.left_out > 0 {
        rest.push(count(detail.left_out as usize, "object"));
    }
    if !rest.is_empty() {
        let and = if all.is_empty() { "" } else { "And " };
        let more = if detail.left_out > 0 {
            " that are not listed here"
        } else {
            ""
        };
        all.push(soft(t, format!("{and}{}{more}", rest.join(", "))).key("rest"));
    }
    all
}

/// The name of an object, or else what it is.
fn object_name(object: &EditedObject) -> String {
    /// What other maps draw, beside businesses.
    const KEYS: [&str; 14] = [
        "highway",
        "building",
        "railway",
        "public_transport",
        "natural",
        "landuse",
        "barrier",
        "man_made",
        "historic",
        "power",
        "waterway",
        "emergency",
        "entrance",
        "boundary",
    ];
    let tag = |key: &str| object.tags.get(key).cloned();
    let address = || {
        let number = tag("addr:housenumber")?;
        let street = tag("addr:street").or_else(|| tag("addr:place"));
        Some(street.map_or_else(|| number.clone(), |street| format!("{street} {number}")))
    };
    let other = || {
        KEYS.iter()
            .find_map(|key| Some(format!("{key}={}", object.tags.get(*key)?)))
    };
    let name = tag("name").or_else(|| kinds::place_tag(&object.tags));
    name.or_else(address).or_else(other).unwrap_or_else(|| {
        match object.object.kind {
            ObjectType::Node => "Point",
            ObjectType::Way => "Line or area",
            ObjectType::Relation => "Relation",
        }
        .into()
    })
}

fn object(t: &Theme, object: &EditedObject) -> El {
    let word = match object.deed {
        Deed::Added => "Added",
        Deed::Changed => "Changed",
        Deed::Deleted => "Deleted",
    };
    let name = object_name(object);
    let kind = kinds::place_tag(&object.tags).filter(|kind| *kind != name);
    let heading = row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(mark(t, object.deed, MARK))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(name.clone())
                        .font(t.font(NAME))
                        .color(t.text)
                        .w_full()
                        .wrap(),
                )
                .children(kind.map(|kind| small(t, kind))),
        )
        .child(text(word).font(t.font(SMALL)).color(t.text_secondary));
    let mut card = col()
        .key(format!("object-{}", object.object))
        .label(format!("{name}, {word}"))
        .w_full()
        .padding(EDGE)
        .gap(8.0)
        .radius(CARD_RADIUS)
        .fill(t.card)
        .child(heading.px(EDGE).py(5.0));
    let caption = |words| soft(t, words).px(EDGE);
    if let Some(metres) = object.moved_m {
        let words = if metres < 1000.0 {
            format!("Moved by {metres:.0} m")
        } else {
            format!("Moved by {:.1} km", metres / 1000.0)
        };
        card = card.child(caption(words));
    }
    if object.reshaped {
        let words = match object.object.kind {
            ObjectType::Relation => "Members changed",
            _ => "Shape changed",
        };
        card = card.child(caption(words.into()));
    }
    let details = published(object);
    if details.is_empty() {
        if object.deed == Deed::Changed && object.moved_m.is_none() && !object.reshaped {
            card = card.child(caption("Nothing that can be shown here.".into()));
        }
        return card;
    }
    let list = match object.deed {
        Deed::Changed => summary::rows().children(details.iter().map(|d| summary::detail(t, d))),
        deed => summary::group(t, deed, &details),
    };
    card.child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_named_without_their_version() {
        let name = |made_with: &str| {
            let mut edit = crate::edits::tests::edit(1, 1);
            edit.by_pinhole = made_with.starts_with("OSM Companion");
            edit.made_with = Some(made_with.into());
            app_name(&edit)
        };
        for (made_with, expected) in [
            ("iD 2.43.1", "iD"),
            ("StreetComplete 62.0", "StreetComplete"),
            ("JOSM/1.5 (19700 en)", "JOSM"),
            ("CoMaps android 2026.11.07-16", "CoMaps android"),
            ("OSM Companion 0.1.0", APP_NAME),
        ] {
            assert_eq!(name(made_with).as_deref(), Some(expected));
        }
        assert_eq!(name("1.0"), None);
    }
}
