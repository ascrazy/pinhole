//! Signing in with OpenStreetMap, and the page about the mapper.

use pinhole_design::{
    BODY, CARD_RADIUS, COMPACT_HEIGHT, Confirmation, Effect, MARGIN, NAME, TITLE, TOP_GAP, Theme,
    button, link_row, nobody, portrait, small, soft,
};
use rune::{Align, Color, El, ScrollSpec, Tx, col, el, row, text};

use super::{ai, back, message_room, messages};
use crate::{
    app::{Ask, Me, State, Ui},
    labels::count,
    osm::Site,
};

/// Opens the account from the home screen. Without one, it is where signing in and the AIs are.
pub fn opener(s: &State, t: &Theme) -> Option<El> {
    let (label, face) = match &s.me {
        Me::Unknown => return None,
        Me::Guest => ("Not signed in. Account and AI".to_owned(), nobody(t, 40.0)),
        Me::In(name) => (format!("Account of {name}"), portrait(t, name, 40.0)),
    };
    Some(
        el().key("account")
            .label(label)
            .size(44.0, 44.0)
            .center()
            .press_scale(0.94)
            .child(face)
            .on_press(|s: &mut State, tx: &mut Tx| s.open_account(tx)),
    )
}

/// Says that this phone may not edit for the mapper: they have not signed in since phones publish by themselves, or
/// OpenStreetMap does not accept that any more. Everything up to publishing still works, so without a place that
/// waits for it, only the page about the account says it.
pub fn refused(s: &State, t: &Theme, only_if_needed: bool) -> Option<El> {
    if !matches!(s.me, Me::In(_)) || s.is_signed_in {
        return None;
    }
    let title = match s.needs_sign_in() {
        0 if only_if_needed => return None,
        0 => "Sign in to publish".to_owned(),
        1 => "1 place is waiting".to_owned(),
        n => format!("{n} places are waiting"),
    };
    let words = "This phone sends your edits to OpenStreetMap itself, and needs your permission for that. \
                 Everything you did is still here.";
    let again = button(t, "sign-in-again", "Sign in with OpenStreetMap")
        .min_h(t.size.high(COMPACT_HEIGHT, NAME));
    let strip = el()
        .pin(Some(0.0), Some(0.0), None, Some(0.0))
        .w(5.0)
        .fill(t.waiting);
    Some(
        col()
            .key("refused")
            .w_full()
            .padding(14.0)
            .pl(19.0)
            .gap(6.0)
            .clip_rounded(CARD_RADIUS)
            .fill(t.card)
            .child(strip)
            .child(text(title).font(t.font(NAME)).color(t.text).w_full().wrap())
            .child(soft(t, words))
            .child(
                col()
                    .w_full()
                    .pt(6.0)
                    .child(again.on_press(|s: &mut State| s.sign_in(None))),
            ),
    )
}

/// Our server has an account only for those who use Pinhole AI.
fn delete_words(s: &State) -> &'static str {
    if s.has_pinhole {
        "Delete my photos and Pinhole AI account"
    } else {
        "Delete my photos and places"
    }
}

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let Me::In(name) = &s.me else {
        return without(s, ui);
    };
    let card = || col().w_full().radius(CARD_RADIUS).fill(t.card);
    let head = col()
        .w_full()
        .pb(14.0)
        .gap(8.0)
        .items_center()
        .child(portrait(t, name, 84.0))
        .child(
            text(name.clone())
                .font(t.font(TITLE))
                .color(t.text)
                .max_w_full()
                .truncate(),
        );
    let address = Site::of_this_app().profile(name);
    let profile = el()
        .key("profile")
        .label("Profile on OpenStreetMap")
        .max_w_full()
        .min_h(t.size.high(40.0, BODY))
        .px(14.0)
        .center()
        .child(
            text("Profile on OpenStreetMap")
                .font(t.font(BODY))
                .color(t.action_text)
                .align(Align::Center)
                .shrink()
                .min_w(0.0)
                .wrap(),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| s.browse(&address, tx));
    let head = head.child(profile);
    let words = text("Your edits").font(t.font(NAME)).color(t.text).wrap();
    let edits = link_row(t, "open-edits", "Your edits", None, words)
        .on_press(|s: &mut State, tx: &mut Tx| s.open_edits(tx));
    let action = |key: &str, words: &str, color: Color| {
        row()
            .key(key.to_owned())
            .label(words.to_owned())
            .w_full()
            .min_h(t.size.high(54.0, BODY))
            .px(14.0)
            .py(6.0)
            .items_center()
            .child(
                text(words.to_owned())
                    .font(t.font(BODY))
                    .color(color)
                    .shrink()
                    .min_w(0.0)
                    .wrap(),
            )
    };
    let ways_out = card()
        .child(action("sign-out", "Sign out", t.text).on_press(|s: &mut State| s.ask(Ask::SignOut)))
        .child(el().w_full().h(1.0).fill(t.control_track))
        .child(
            action("delete-account", delete_words(s), t.danger_text)
                .on_press(|s: &mut State| s.ask(Ask::Delete)),
        );
    let page = col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .child(row().w_full().child(back(t, "account", "Photos")))
        .child(
            col()
                .key("account-content")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(16.0)
                .pb(MARGIN + message_room(ui))
                .gap(10.0)
                // Small phones have no room for all of it.
                .scroll(ScrollSpec::default())
                .child(head)
                .children(refused(s, t, false))
                .child(edits)
                .children(ai::blocks(s, ui))
                .child(ways_out)
                .child(small(
                    t,
                    "Your photos and places are only on this phone. Deleting removes them from Pinhole, and not from your gallery. Your edits stay on OpenStreetMap.",
                ))
                .child(about_the_map(t)),
        );
    el().w_full()
        .h_full()
        .child(page)
        .child(
            col()
                .pin(Some(MARGIN), None, Some(MARGIN), Some(MARGIN))
                .child(messages(s, ui, "account", true)),
        )
        .children(question(s, ui, name))
}

/// The same page for someone without an account: what one is for, and the AIs, which work without.
fn without(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let card = col()
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(CARD_RADIUS)
        .fill(t.card);
    let words = "Add photos and check them without an account. Everything stays on this phone. You only need to \
                 sign in to publish.";
    let sign_in = card
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(nobody(t, 44.0))
                .child(
                    text("Not signed in")
                        .font(t.font(TITLE))
                        .color(t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        )
        .child(soft(t, words))
        .child(
            button(t, "sign-in", "Sign in with OpenStreetMap")
                .on_press(|s: &mut State| s.sign_in(None)),
        );
    let page = col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .child(row().w_full().child(back(t, "account", "Photos")))
        .child(
            col()
                .key("account-content")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(16.0)
                .pb(MARGIN + message_room(ui))
                .gap(10.0)
                .scroll(ScrollSpec::default())
                .child(sign_in)
                .children(ai::blocks(s, ui))
                .child(about_the_map(t)),
        );
    el().w_full()
        .h_full()
        .child(page)
        .child(
            col()
                .pin(Some(MARGIN), None, Some(MARGIN), Some(MARGIN))
                .child(messages(s, ui, "account", true)),
        )
        .children(question(s, ui, ""))
}

/// What OpenStreetMap's licence and its trademark policy ask an app to say.
fn about_the_map(t: &Theme) -> El {
    col()
        .key("about-the-map")
        .w_full()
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
            "OpenStreetMap is a trademark of the OpenStreetMap Foundation, and is used with their \
             permission. Pinhole is not endorsed by or affiliated with the OpenStreetMap Foundation.",
        ))
}

/// Asks before signing out or deleting the account.
fn question(s: &State, ui: &Ui, name: &str) -> Vec<El> {
    let Some(ask) = &s.ask else { return Vec::new() };
    let asked = match ask {
        Ask::SignOut => {
            let mut words = format!(
                "Your photos and places stay on this phone, and are here again when you sign in as {name}. Nobody \
                 else sees them until then."
            );
            let waiting = s.not_sent();
            if waiting > 0 {
                let (are, they) = match waiting {
                    1 => ("is", "It waits"),
                    _ => ("are", "They wait"),
                };
                let waiting = count(waiting, "place");
                words = format!(
                    "{waiting} {are} not sent yet. {they} until you sign in again. {words}"
                );
            }
            if s.plan.plan.is_some() {
                words += " ChatGPT is disconnected.";
            }
            Confirmation {
                title: "Sign out?",
                words,
                confirm: "Sign out",
                cancel: "Stay signed in",
                effect: Effect::Plain,
            }
        }
        Ask::Delete => {
            let account = match s.has_pinhole {
                true => ", and your account for Pinhole AI",
                false => "",
            };
            Confirmation {
                title: "Delete everything?",
                words: format!(
                    "All your photos and places are deleted from Pinhole, also those that you have not checked or \
                     sent yet{account}. This cannot be undone. Your gallery keeps its photos, and OpenStreetMap \
                     your edits."
                ),
                confirm: delete_words(s),
                cancel: "Keep everything",
                effect: Effect::Destroy,
            }
        }
        Ask::DisconnectPlan => ai::disconnect_question(s.ai.is_pinhole_on),
        _ => return super::anywhere(s, ui),
    };
    super::ask(ui, ask, asked)
}
