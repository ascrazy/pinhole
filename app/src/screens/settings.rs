//! What this phone is connected to, and what it does with everything on it. Photos and places belong to the phone, so
//! nobody has to be signed in for this page either.

use pinhole_design::{
    BODY, CARD_RADIUS, Confirmation, Effect, MARGIN, NAME, ROW_SIDE, SMALL, TOP_GAP, Theme,
    breaking, half,
    icons::{GEAR, LOGO, OPENSTREETMAP},
    link_row, page_title, small, soft,
};
use rune::{Color, El, ScrollSpec, Tx, col, el, icon, row, text};

use super::{ai, back, message_room, messages, toast};
use crate::{
    app::{APP_NAME, Ask, COPIED, Me, State, Ui},
    labels::count,
    osm::Site,
    server::VERSION,
};

/// Above what Android itself shows at the bottom for a few seconds after something was copied. It covers the app.
pub(crate) const ABOVE_CLIPBOARD: f32 = 112.0;

/// Opens the settings from the home screen. It looks the same whoever is signed in.
pub fn opener(t: &Theme) -> El {
    row()
        .key("settings")
        .label("Settings")
        .size(44.0, 44.0)
        // It ends where the photos below do.
        .justify_end()
        .items_center()
        .press_scale(0.94)
        .child(icon(&GEAR, 26.0).color(t.text))
        .on_press(|s: &mut State, tx: &mut Tx| s.open_settings(tx))
}

/// The name of a block, or of several.
pub(super) fn title(t: &Theme, words: &str) -> El {
    text(words.to_owned())
        .font(t.font(NAME))
        .color(t.text)
        .w_full()
        .wrap()
}

/// Above the blocks of a section, with a line about them.
pub(super) fn section(t: &Theme, name: &str, about: Option<&str>) -> El {
    col()
        .w_full()
        .px(ROW_SIDE)
        .pt(8.0)
        .gap(2.0)
        .child(title(t, name))
        .children(about.map(|about| small(t, about)))
}

/// Between the parts of a block.
pub(super) const BLOCK_GAP: f32 = 10.0;

pub(super) fn block(t: &Theme, key: &str) -> El {
    let block = col()
        .key(key.to_owned())
        .w_full()
        .padding(14.0)
        .gap(BLOCK_GAP);
    block.radius(CARD_RADIUS).fill(t.card)
}

/// What a block is about: its logo and name, with a line about how it is, and what can be done with it at the end.
pub(super) fn heading(t: &Theme, logo: El, name: &str, line: El, end: Option<El>) -> El {
    let names = col().grow(1.0).min_w(0.0).gap(1.0);
    row()
        .key("heading")
        .w_full()
        .min_h(40.0)
        .gap(12.0)
        .items_center()
        .child(el().size(32.0, 32.0).center().child(logo))
        .child(names.child(title(t, name)).child(line))
        .children(end)
}

/// The line below the name.
pub(super) fn line(t: &Theme, words: &str, color: Color) -> El {
    text(words.to_owned())
        .font(t.font(SMALL))
        .color(color)
        .w_full()
        .wrap()
}

/// At the end of a heading that is not connected yet, and so a button as a whole.
pub(super) fn sign_in(t: &Theme) -> El {
    text("Sign in").font(t.font(BODY)).color(t.action_text)
}

/// Who is signed in.
pub(super) fn who(t: &Theme, name: &str) -> El {
    text(format!("Signed in as {name}"))
        .font(t.font(BODY))
        .color(t.text)
        .w_full()
        .wrap_anywhere()
}

/// The two things that can be done with a connection.
pub(super) fn actions(t: &Theme, both: [El; 2]) -> El {
    let both = both.map(|action| action.fill(t.control_track));
    breaking(t, row()).w_full().gap(8.0).children(both)
}

fn waiting(places: usize) -> String {
    let are = if places == 1 { "is" } else { "are" };
    format!("{} {are} waiting", count(places, "place"))
}

/// How much waits for the mapper, with a dot, because it is news.
fn waits(t: &Theme, places: usize) -> El {
    row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(el().size(8.0, 8.0).radius(4.0).fill(t.waiting))
        .child(line(t, &waiting(places), t.text).shrink().min_w(0.0))
}

fn logo() -> El {
    icon(&OPENSTREETMAP, 32.0)
}

/// OpenStreetMap as something to sign in to.
fn not_connected(s: &State, t: &Theme, key: &str) -> El {
    let places = s.needs_sign_in();
    let about = match &s.me {
        // It has ended by itself.
        Me::In(name) => format!("{name} has to sign in again"),
        _ => "To publish your edits".to_owned(),
    };
    let label = match places {
        0 => format!("Sign in with OpenStreetMap. {about}"),
        n => format!("Sign in with OpenStreetMap. {}", waiting(n)),
    };
    let words = match places {
        0 => line(t, &about, t.text_secondary),
        n => waits(t, n),
    };
    let row = heading(t, logo(), "OpenStreetMap", words, Some(sign_in(t)))
        .key(key.to_owned())
        .label(label)
        .press_scale(0.99)
        .on_press(|s: &mut State| s.sign_in(None));
    block(t, &format!("{key}-card")).child(row)
}

/// Says on the home screen that places wait until the mapper signs in. Everything up to publishing works without that,
/// so otherwise only the settings say it.
pub fn waiting_for_sign_in(s: &State, t: &Theme) -> Option<El> {
    (s.needs_sign_in() > 0).then(|| not_connected(s, t, "sign-in-to-publish"))
}

fn publishing(s: &State, t: &Theme) -> Vec<El> {
    let head = section(t, "Publishing", None).key("publishing");
    let name = match &s.me {
        Me::In(name) if s.is_signed_in => name,
        _ => return vec![head, not_connected(s, t, "sign-in")],
    };
    let address = Site::of_this_app().profile(name);
    let profile = half(t, "profile", "Profile")
        .on_press(move |s: &mut State, tx: &mut Tx| s.browse(&address, tx));
    let disconnect =
        half(t, "sign-out", "Disconnect").on_press(|s: &mut State| s.ask(Ask::SignOut));
    let others = s.waits_for_others();
    let others = (others > 0).then(|| {
        let places = count(others, "place");
        let (wait, them) = if others == 1 {
            ("waits", "it")
        } else {
            ("wait", "them")
        };
        soft(
            t,
            format!("{places} {wait} for the account that published {them}."),
        )
        .key("waits-for-others")
    });
    let card = block(t, "openstreetmap")
        .child(heading(
            t,
            logo(),
            "OpenStreetMap",
            line(t, "Connected", t.done_text),
            None,
        ))
        .child(who(t, name))
        .children(others)
        .child(actions(t, [profile, disconnect]));
    let words = |words: &str| {
        text(words.to_owned())
            .font(t.font(NAME))
            .color(t.text)
            .wrap()
    };
    let edits = "My changesets";
    let edits = link_row(t, "open-edits", edits, None, words(edits))
        .on_press(|s: &mut State, tx: &mut Tx| s.open_edits(tx));
    let stale = "Find places to update";
    let stale = link_row(t, "open-stale", stale, None, words(stale))
        .on_press(|s: &mut State, tx: &mut Tx| s.open_stale(tx));
    vec![head, card, edits, stale]
}

fn this_phone(t: &Theme) -> [El; 3] {
    let words = "Delete all photos and places";
    let delete = row()
        .key("delete-all")
        .label(words)
        .w_full()
        .min_h(t.size.high(54.0, BODY))
        .px(ROW_SIDE)
        .py(6.0)
        .items_center()
        .radius(CARD_RADIUS)
        .fill(t.card)
        .press_scale(0.99)
        .child(
            text(words)
                .font(t.font(BODY))
                .color(t.danger_text)
                .shrink()
                .min_w(0.0)
                .wrap(),
        )
        .on_press(|s: &mut State| s.ask(Ask::DeleteAll));
    let about = "Your photos and places are only here.";
    [
        section(t, "This phone", Some(about)).key("this-phone"),
        link_row(
            t,
            "open-diagnostics",
            "Diagnostics",
            None,
            title(t, "Diagnostics"),
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.diagnostics(tx)),
        delete,
    ]
}

/// Which version this is, and the way to a newer one.
fn this_app(s: &State, t: &Theme) -> El {
    let installed = VERSION.map_or("For development".to_owned(), |it| format!("Version {it}"));
    let words = match &s.newer {
        Some(newer) => format!("{installed}. {newer} is available"),
        None => installed,
    };
    let update = s
        .newer
        .is_some()
        .then(|| text("Update").font(t.font(BODY)).color(t.action_text));
    let about = line(t, &words, t.text_secondary);
    let row = heading(t, icon(&LOGO, 32.0), APP_NAME, about, update);
    let row = match &s.newer {
        Some(_) => row
            .key("update")
            .label(format!("Update {APP_NAME}. {words}"))
            .press_scale(0.99)
            .on_press(|s: &mut State, tx: &mut Tx| s.get_update(tx)),
        None => row,
    };
    block(t, "this-app").child(row)
}

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let page = col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .child(row().w_full().child(back(t, "settings", "Photos")))
        .child(
            col()
                .key("settings-content")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .pb(MARGIN + message_room(ui))
                // Small phones have no room for all of it.
                .scroll(ScrollSpec::default())
                .child(page_title(t, "Settings"))
                .child(
                    col()
                        .w_full()
                        .px(MARGIN)
                        .pt(8.0)
                        .gap(10.0)
                        .children(publishing(s, t))
                        .children(ai::blocks(s, ui))
                        .children(this_phone(t))
                        .child(this_app(s, t))
                        .child(about_the_map(t)),
                ),
        );
    el().w_full()
        .h_full()
        .child(page)
        .child(
            col()
                .pin(Some(MARGIN), None, Some(MARGIN), Some(MARGIN))
                .child(messages(s, ui, "settings", true)),
        )
        .child(
            row()
                .pin(Some(MARGIN), None, Some(MARGIN), Some(ABOVE_CLIPBOARD))
                .justify_center()
                .children(s.has_copied().then(|| toast(t, COPIED))),
        )
        .children(question(s, ui))
}

/// What OpenStreetMap's licence and its trademark policy ask an app to say.
fn about_the_map(t: &Theme) -> El {
    col()
        .key("about-the-map")
        .w_full()
        .px(ROW_SIDE)
        .pt(8.0)
        .gap(10.0)
        .child(
            el().key("map-licence")
                .label("Map data © OpenStreetMap contributors")
                .w_full()
                .child(
                    small(t, "Map data © OpenStreetMap contributors, under the Open Database License")
                        .color(t.action_text),
                )
                .on_press(|s: &mut State, tx: &mut Tx| s.browse(super::COPYRIGHT, tx)),
        )
        .child(small(
            t,
            "OpenStreetMap and its logo are trademarks of the OpenStreetMap Foundation, and are used with their \
             permission. Pinhole is not endorsed by or affiliated with the OpenStreetMap Foundation.",
        ))
}

/// Asks before something is disconnected or deleted.
fn question(s: &State, ui: &Ui) -> Vec<El> {
    let Some(ask) = &s.ask else { return Vec::new() };
    let asked = match ask {
        Ask::SignOut => {
            let kept = "Your photos and places stay on this phone.";
            let words = match s.on_their_way() {
                0 => format!("{kept} To publish again, you sign in again."),
                1 => format!("1 place is not sent yet. It waits until you sign in again. {kept}"),
                n => format!(
                    "{n} places are not sent yet. They wait until you sign in again. {kept}"
                ),
            };
            Confirmation {
                title: "Disconnect OpenStreetMap?",
                words,
                confirm: "Disconnect",
                cancel: "Keep it connected",
                effect: Effect::Plain,
            }
        }
        Ask::DeleteAll => {
            let waiting = match s.not_sent() {
                0 => String::new(),
                1 => " 1 place is not sent yet, and never will be.".into(),
                n => format!(" {n} places are not sent yet, and never will be."),
            };
            let is_connected = s.is_signed_in || s.has_pinhole || s.plan.plan.is_some();
            let stays = if is_connected {
                " You stay signed in."
            } else {
                ""
            };
            Confirmation {
                title: "Delete all photos and places?",
                words: format!(
                    "Everything that you have added and decided is deleted from Pinhole.{waiting} This cannot be \
                     undone. Your gallery keeps its photos, and OpenStreetMap your edits.{stays}"
                ),
                confirm: "Delete everything",
                cancel: "Keep everything",
                effect: Effect::Destroy,
            }
        }
        _ => {
            return ai::question(s, ask).map_or_else(
                || super::anywhere(s, ui),
                |asked| super::ask(ui, ask, asked),
            );
        }
    };
    super::ask(ui, ask, asked)
}
