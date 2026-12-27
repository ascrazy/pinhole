//! What the mapper has changed on OpenStreetMap: a list of all edits, and each one in detail.

use std::borrow::Cow;

use osm_companion_api::{
    Deed, Edit, EditDetail, EditedObject, EditedTag, HoursRule, ObjectType, kinds,
};
use pinhole_design::{
    Alert, BODY, CARD_RADIUS, HEADING, MARGIN, NAME, ROW_RADIUS, SMALL, TITLE, Theme, alert, arrow,
    button, empty,
    icons::{LOGO, MINUS, PENCIL, PLUS},
    middle, plain_button, shortened, soft,
};
use rune::{Color, El, GrowthSpec, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::Spinner;

use super::{back, check, covered, messages, waiting, waiting_page};
use crate::{
    app::{APP_NAME, State, Ui},
    edits::{AHEAD, Line, MAP_HEIGHT, MAP_SIDE},
    labels::{clock, count},
};

/// Side of the picture beside an edit.
const SIGN: f32 = 36.0;
/// Between the edge of an object and what it says.
const INSIDE: f32 = 14.0;
/// Side of the mark that says what happened to an object.
const MARK: f32 = 24.0;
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
        let later = "Your edits appear here once there is a connection.";
        waiting_page(s, ui, "Loading your edits…", later).key("edits-loading")
    };
    let page = col()
        .w_full()
        .h_full()
        .child(row().w_full().child(back(t, "edits", "Account")))
        .child(
            col()
                .w_full()
                .px(16.0)
                .pb(8.0)
                .child(text("Your edits").font(t.font(HEADING)).color(t.text)),
        )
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
        .pb(24.0 + covered(s, ui))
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
        .grow(1.0)
        .min_w(0.0)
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
    row()
        .label(format!("{}, {about}", comment(edit)))
        .w_full()
        .items_center()
        .gap(12.0)
        .padding(12.0)
        .radius(ROW_RADIUS)
        .fill(t.card)
        .press_scale(0.99)
        .child(sign(t, edit, SIGN))
        .child(words)
        .child(arrow(t))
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
        .pb(24.0 + covered(s, ui))
        .gap(12.0)
        .children(map(s, ui, edit, known))
        .child(about(t, edit))
        .children(match detail {
            Some(Ok(detail)) => changes(ui, detail),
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
        })
        .child(link(t, edit));
    let page = col()
        .w_full()
        .h_full()
        .child(row().w_full().pb(8.0).child(back(t, "edit", "Edits")))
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
    with_messages(s, ui, "edit", page)
}

fn link(t: &Theme, edit: &Edit) -> El {
    let url = edit.url.clone();
    plain_button(t, "open-edit", "See it on OpenStreetMap")
        .w_full()
        .on_press(move |s: &mut State, tx: &mut Tx| s.browse(&url, tx))
}

/// What the edit is about, when it was made and with which app.
fn about(t: &Theme, edit: &Edit) -> El {
    let when = clock(&edit.created_at).map(|time| time.format("%A, %-d %B %Y, %H:%M").to_string());
    let made_with = if edit.by_pinhole {
        format!("Made with {APP_NAME}")
    } else {
        match &edit.made_with {
            Some(name) => format!("Made with {name}"),
            None => "Made with an unknown app".into(),
        }
    };
    let color = if edit.by_pinhole {
        t.text
    } else {
        t.text_secondary
    };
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
        .children(when.map(|when| soft(t, when)))
        .child(
            row()
                .key("made-with")
                .label(made_with.clone())
                .w_full()
                .gap(8.0)
                .items_center()
                .child(sign(t, edit, MARK))
                .child(shortened(
                    t,
                    text(made_with).font(t.font(BODY)).color(color).shrink(),
                )),
        )
}

/// The part of the map that the edit touched, with a mark on each point.
fn map(s: &State, ui: &Ui, edit: &Edit, detail: Option<&EditDetail>) -> Option<El> {
    /// A smaller area is a point, or hides behind its mark.
    const VISIBLE: f32 = 30.0;
    let (view, size) = State::edit_map(edit, ui.width)?;
    let bounds = edit.bounds?;
    let mut map = el()
        .key("edit-map")
        .label("Map")
        .w_full()
        .h(MAP_HEIGHT)
        .clip_rounded(CARD_RADIUS)
        .radius(CARD_RADIUS)
        .fill(super::map::paper())
        .children(super::map::squares(s, &view, size));
    let corner = |lat, lon| view.position(size, osm_companion_api::Location { lat, lon });
    let (left, top) = corner(bounds.north, bounds.west);
    let (right, bottom) = corner(bounds.south, bounds.east);
    let (w, h) = (right - left, bottom - top);
    if w.max(h) > VISIBLE {
        // A straight line has an area as well.
        let (w, h) = (w.max(8.0), h.max(8.0));
        map = map.child(
            el().absolute((left + right - w) / 2.0, (top + bottom - h) / 2.0)
                .size(w, h)
                .radius(6.0)
                .fill(ui.theme.action.alpha(0.1))
                .border(2.0, ui.theme.action.alpha(0.7)),
        );
    }
    let objects = detail.map_or(&[][..], |detail| &detail.objects);
    // The first ones are the most important ones, so they lie on top.
    let marks = objects.iter().rev().filter_map(|object| {
        let (x, y) = view.position(size, object.location?);
        let mark = mark(&ui.theme, object.deed, MARK)
            .absolute(x - MARK / 2.0, y - MARK / 2.0)
            .border(2.0, Color::WHITE)
            .shadow(1.0, 4.0, Color::BLACK.alpha(0.35));
        Some(mark)
    });
    Some(map.children(marks).child(super::map::credit(ui.theme.size)))
}

/// What happened to an object, on the map and beside its name.
pub fn mark(t: &Theme, deed: Deed, side: f32) -> El {
    let (color, sign) = match deed {
        Deed::Added => (t.done, &PLUS),
        Deed::Changed => (t.action, &PENCIL),
        Deed::Deleted => (t.danger, &MINUS),
    };
    el().size(side, side)
        .radius(side / 2.0)
        .center()
        .fill(color)
        .child(icon(sign, side * 0.55).color(t.on_color))
}

fn changes(ui: &Ui, detail: &EditDetail) -> Vec<El> {
    let t = &ui.theme;
    let mut all: Vec<_> = detail.objects.iter().map(|each| object(ui, each)).collect();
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

fn object(ui: &Ui, object: &EditedObject) -> El {
    let t = &ui.theme;
    let word = match object.deed {
        Deed::Added => "added",
        Deed::Changed => "changed",
        Deed::Deleted => "deleted",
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
                .children(kind.map(|kind| {
                    let kind = text(kind).font(t.font(SMALL)).color(t.text_secondary);
                    kind.w_full().wrap()
                })),
        )
        .child(text(word).font(t.font(SMALL)).color(t.text_secondary));
    // For an object that is new or gone, the heading says those two already.
    let is_said = |tag: &&EditedTag| {
        object.deed != Deed::Changed
            && (tag.key == "name"
                || kinds::KEYS
                    .iter()
                    .find(|key| object.tags.contains_key(**key))
                    == Some(&&*tag.key))
    };
    let mut facts = Vec::new();
    if let Some(metres) = object.moved_m {
        let words = if metres < 1000.0 {
            format!("Moved by {metres:.0} m")
        } else {
            format!("Moved by {:.1} km", metres / 1000.0)
        };
        facts.push(fact(t, &words, ""));
    }
    if object.reshaped {
        let title = match object.object.kind {
            ObjectType::Relation => "Members",
            _ => "Shape",
        };
        facts.push(fact(t, title, "changed"));
    }
    let told = object.changes.iter().filter(|tag| !is_said(tag));
    facts.extend(told.map(|tag| change(ui, object.deed, tag)));
    if facts.is_empty() && object.deed == Deed::Changed {
        facts.push(soft(t, "Nothing that can be shown here."));
    }
    let line = (!facts.is_empty()).then(|| el().w_full().h(1.0).fill(t.control_track));
    col()
        .key(format!("object-{}", object.object))
        .label(format!("{name}, {word}"))
        .w_full()
        .padding(INSIDE)
        .gap(12.0)
        .radius(CARD_RADIUS)
        .fill(t.card)
        .child(heading)
        .children(line)
        .children(facts)
}

/// One thing about an object. Its value goes below.
fn fact(t: &Theme, title: &str, word: &str) -> El {
    col()
        .w_full()
        .gap(3.0)
        .child(check::heading(t, title, word))
}

fn value(t: &Theme, words: &str) -> El {
    let words = text(words.to_owned()).font(t.font(BODY)).color(t.text);
    words.w_full().wrap_anywhere()
}

/// What is not on the map any more.
pub fn gone(t: &Theme, words: &str) -> El {
    let words = text(words.to_owned())
        .font(t.font(BODY))
        .color(t.text_secondary)
        .strike(0, words.len(), None);
    words.w_full().wrap_anywhere()
}

fn change(ui: &Ui, deed: Deed, tag: &EditedTag) -> El {
    let t = &ui.theme;
    // For an object that is new or gone, that goes for all of it.
    let word = match (&tag.old, &tag.new) {
        _ if deed != Deed::Changed => "",
        (None, _) => "new",
        (_, None) => "removed",
        _ => "",
    };
    let fact = fact(t, &tag.key, word);
    if let Some(new) = &tag.new_hours
        && (tag.old_hours.is_some() || tag.old.is_none())
    {
        return fact.child(hours(ui, tag.old_hours.as_deref(), new).pt(4.0));
    }
    let old = tag.old.as_ref().map(|old| gone(t, old));
    let new = tag.new.as_ref().map(|new| value(t, new));
    fact.children(old).children(new)
}

fn hours(ui: &Ui, old: Option<&[HoursRule]>, new: &[HoursRule]) -> El {
    let width = ui.width - 2.0 * (MAP_SIDE + INSIDE);
    check::hours(&ui.theme, width, old, new, ["Before", "After"])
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
