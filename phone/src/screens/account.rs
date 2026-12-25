//! Signing in with OpenStreetMap, and the page about the mapper.

use osm_companion_api::Walk;
use rune::{
    Align, BackGestureEvent, Color, El, ScrollSpec, Tx, col, el, icon, row, text, tok::Theme,
};
use rune_kit::Spinner;

use super::{
    BODY, HEADING, NAME, SMALL, back, button, filled, messages, orange, quiet_button, red, rising,
    soft, walk::NEXT, walks::LOGO,
};
use crate::{
    app::{APP_NAME, Ask, Me, State, Ui},
    labels::count,
    session::Trouble,
};

const TITLE: rune::TextStyle = rune::TextStyle::new(21.0, 600.0);
const NEW_ACCOUNT: &str = "https://www.openstreetmap.org/user/new";
const LOG_OUT: &str = "https://www.openstreetmap.org/logout";

fn centered(t: &Theme, words: impl Into<String>, font: rune::TextStyle) -> El {
    text(words.into())
        .font(font)
        .color(t.text_secondary)
        .align(Align::Center)
        .max_w(310.0)
        .wrap()
}

/// The first letter of the name, as a picture of the mapper.
fn portrait(name: &str, size: f32) -> El {
    let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let font = rune::TextStyle::new(size * 0.42, 600.0);
    el().size(size, size)
        .center()
        .radius(size / 2.0)
        .fill(Color::srgb_u8(0x1f, 0x5b, 0x41))
        .child(text(letter).font(font).color(Color::WHITE))
}

/// Opens the account from the home screen.
pub fn opener(s: &State) -> Option<El> {
    let Me::In(name) = &s.me else { return None };
    Some(
        el().key("account")
            .label(format!("Account of {name}"))
            .size(44.0, 44.0)
            .center()
            .press_scale(0.94)
            .child(portrait(name, 40.0))
            .on_press(|s: &mut State, tx: &mut Tx| s.open_account(tx)),
    )
}

/// The first page for someone who is not signed in.
pub fn sign_in(s: &State, ui: &Ui, trouble: Option<&Trouble>) -> El {
    let t = &ui.theme;
    let middle = col().w_full().grow(1.0).gap(14.0).center();
    let foot = col().w_full().gap(10.0).items_center();
    let (middle, foot) = if let Some(Trouble::NotInvited(name)) = trouble {
        (
            middle
                .key("not-invited")
                .child(portrait(name, 84.0))
                .child(text(format!("Hi, {name}")).font(TITLE).color(t.text))
                .child(centered(
                    t,
                    "Pinhole is invite-only for now. Your OpenStreetMap account isn't on the list yet.",
                    BODY,
                )),
            foot.child(
                button(t, "sign-in", "Check again")
                    .on_press(|s: &mut State| s.sign_in()),
            )
            .child(quiet_button(t, "other-account", "Use another account").on_press(
                |s: &mut State, tx: &mut Tx| {
                    // The browser would choose the same account again.
                    s.me = Me::Out(None);
                    s.notice = Some("Log out on openstreetmap.org, then sign in here again".into());
                    s.browse(LOG_OUT, tx);
                },
            )),
        )
    } else {
        let words = match trouble {
            None | Some(Trouble::NotInvited(_)) => None,
            Some(Trouble::Denied) => {
                Some("Pinhole needs your permission to send what you check.".to_owned())
            }
            Some(Trouble::Expired) => Some("That took too long. Please sign in again.".into()),
            Some(Trouble::Failed(why)) => Some(format!("Signing in did not work: {why}")),
        };
        let words = words.map(|words| {
            centered(t, words, SMALL)
                .key("sign-in-problem")
                .color(red())
        });
        let hint = "An AI service reads your photos. Other mappers can't see them. What you send to \
                    the map is public, under your OpenStreetMap name.";
        (
            middle
                .key("sign-in-page")
                .child(icon(&LOGO, 104.0))
                .child(text(APP_NAME).font(HEADING).color(t.text))
                .child(centered(
                    t,
                    "Photograph shop doors on a walk, and turn them into pins on OpenStreetMap.",
                    BODY,
                )),
            foot.children(words)
                .child(centered(t, hint, SMALL))
                .child(
                    button(t, "sign-in", "Sign in with OpenStreetMap")
                        .on_press(|s: &mut State| s.sign_in()),
                )
                .child(
                    quiet_button(t, "new-account", "I don't have an account yet")
                        .on_press(|s: &mut State, tx: &mut Tx| s.browse(NEW_ACCOUNT, tx)),
                ),
        )
    };
    col()
        .w_full()
        .h_full()
        .px(16.0)
        .pb(16.0)
        .child(
            col()
                .w_full()
                .pt(16.0)
                .child(messages(s, ui, "sign-in", true)),
        )
        .child(middle)
        .child(foot)
}

/// While the app gets its session.
pub fn arriving(ui: &Ui) -> El {
    let t = &ui.theme;
    col()
        .key("arriving")
        .w_full()
        .h_full()
        .gap(14.0)
        .center()
        .child(Spinner::new().size(28.0).color(t.text).build(&ui.kit))
        .child(centered(t, "Signing in…", BODY))
}

/// Says that OpenStreetMap does not accept the account any more.
pub fn refused(s: &State, t: &Theme) -> Option<El> {
    s.account.as_ref().filter(|account| !account.can_send)?;
    let waiting = s
        .walks
        .iter()
        .map(|walk: &Walk| walk.ready_count)
        .sum::<u32>() as usize;
    let (title, words) = match waiting {
        0 => (
            "Please sign in again".to_owned(),
            "OpenStreetMap no longer lets Pinhole edit for you.",
        ),
        n => (
            format!(
                "{} {} waiting",
                count(n, "place"),
                if n == 1 { "is" } else { "are" }
            ),
            "OpenStreetMap no longer lets Pinhole edit for you. Sign in again to send them.",
        ),
    };
    let again = button(t, "sign-in-again", "Sign in again").h(44.0);
    let strip = el()
        .pin(Some(0.0), Some(0.0), None, Some(0.0))
        .w(5.0)
        .fill(orange());
    Some(
        col()
            .key("refused")
            .w_full()
            .padding(14.0)
            .pl(19.0)
            .gap(6.0)
            .clip_rounded(16.0)
            .fill(t.card)
            .child(strip)
            .child(text(title).font(NAME).color(t.text))
            .child(soft(t, words))
            .child(
                col()
                    .w_full()
                    .pt(6.0)
                    .child(again.on_press(|s: &mut State| s.sign_in())),
            ),
    )
}

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let Me::In(name) = &s.me else { return el() };
    let card = || col().w_full().radius(16.0).fill(t.card);
    let head = col()
        .w_full()
        .pt(6.0)
        .pb(14.0)
        .gap(8.0)
        .items_center()
        .child(portrait(name, 84.0))
        .child(
            text(name.clone())
                .font(TITLE)
                .color(t.text)
                .max_w_full()
                .truncate(),
        );
    let profile = s
        .account
        .as_ref()
        .and_then(|account| account.profile_url.clone());
    let head = head.children(profile.map(|address| {
        el().key("profile")
            .label("Profile on OpenStreetMap")
            .h(40.0)
            .px(14.0)
            .center()
            .child(
                text("Profile on OpenStreetMap")
                    .font(BODY)
                    .color(super::blue()),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| s.browse(&address, tx))
    }));
    let edits = card().child(
        row()
            .key("open-edits")
            .label("Your edits")
            .w_full()
            .h(54.0)
            .px(14.0)
            .items_center()
            .justify_between()
            .child(text("Your edits").font(NAME).color(t.text))
            .child(icon(&NEXT, 16.0).color(t.text_secondary).opacity(0.6))
            .on_press(|s: &mut State, tx: &mut Tx| s.open_edits(tx)),
    );
    let used = s.account.as_ref().map(|account| {
        let share = account.photos_read as f32 / account.photos_limit.max(1) as f32;
        let words = format!("{} of {}", account.photos_read, account.photos_limit);
        let bar = el()
            .w_full()
            .h(8.0)
            .radius(4.0)
            .clip_rounded(4.0)
            .fill(t.control_track)
            .child(
                el().pin_frac(Some(0.0), Some(0.0), Some(1.0 - share.min(1.0)), Some(0.0))
                    .fill(t.text),
            );
        card()
            .key("photos-read")
            .padding(14.0)
            .gap(10.0)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(text("Photos in 24 hours").font(NAME).color(t.text))
                    .child(text(words).font(BODY).color(t.text_secondary)),
            )
            .child(bar)
    });
    let action = |key: &str, words: &str, color: Color| {
        row()
            .key(key.to_owned())
            .label(words.to_owned())
            .w_full()
            .h(54.0)
            .px(18.0)
            .items_center()
            .child(text(words.to_owned()).font(BODY).color(color))
    };
    let ways_out = card()
        .child(
            action("sign-out", "Sign out", t.text)
                .on_press(|s: &mut State, tx: &mut Tx| s.leave(tx)),
        )
        .child(el().w_full().h(1.0).fill(t.control_track))
        .child(
            action("delete-account", "Delete my account and photos", red())
                .on_press(|s: &mut State| s.ask = Some(Ask::Delete)),
        );
    let page = col()
        .w_full()
        .h_full()
        .child(row().w_full().child(back(t, "account", "Walks")))
        .child(
            col()
                .key("account-content")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(16.0)
                .pb(16.0)
                .gap(10.0)
                // Small phones have no room for all of it.
                .scroll(ScrollSpec::default())
                .child(head)
                .children(refused(s, t))
                .child(edits)
                .children(used)
                .child(ways_out)
                .child(
                    text("Deleting removes your walks and photos from Pinhole. Your edits stay on OpenStreetMap.")
                        .font(SMALL)
                        .color(t.text_secondary)
                        .w_full()
                        .wrap(),
                )
                .child(about_the_map(t)),
        );
    el().w_full()
        .h_full()
        .child(page)
        .child(
            col()
                .pin(Some(16.0), None, Some(16.0), Some(24.0))
                .child(messages(s, ui, "account", true)),
        )
        .children(question(s, t, name))
}

/// What OpenStreetMap's licence and its trademark policy ask an app to say.
fn about_the_map(t: &Theme) -> El {
    let small = |words: &str| {
        text(words.to_owned())
            .font(SMALL)
            .color(t.text_secondary)
            .w_full()
            .wrap()
    };
    col()
        .key("about-the-map")
        .w_full()
        .gap(10.0)
        .child(
            el().key("map-licence")
                .label("Map data © OpenStreetMap contributors")
                .w_full()
                .child(
                    small("Map data © OpenStreetMap contributors, under the Open Database License")
                        .color(super::blue()),
                )
                .on_press(|s: &mut State, tx: &mut Tx| s.browse(super::COPYRIGHT, tx)),
        )
        .child(small(
            "OpenStreetMap is a trademark of the OpenStreetMap Foundation, and is used with their \
             permission. Pinhole is not endorsed by or affiliated with the OpenStreetMap Foundation.",
        ))
}

/// A question that has to be answered first.
fn question(s: &State, t: &Theme, name: &str) -> Vec<El> {
    let Some(ask) = s.ask else { return Vec::new() };
    let (title, words, yes, no) = match ask {
        Ask::SignOut => {
            let left = s.waiting_photos();
            let (are, they) = if left == 1 { ("is", "It stays") } else { ("are", "They stay") };
            (
                "Sign out?",
                format!(
                    "{} {are} not uploaded yet. {they} on this phone until you sign in as {name} again.",
                    count(left, "photo")
                ),
                filled("confirm", "Sign out", t.text, t.bg),
                "Stay signed in",
            )
        }
        Ask::Delete => (
            "Delete everything?",
            "All your walks and photos are deleted from Pinhole, also those that you have not checked yet. \
             This cannot be undone. Your edits stay on OpenStreetMap."
                .to_owned(),
            filled("confirm", "Delete my account and photos", red(), Color::WHITE),
            "Keep my account",
        ),
    };
    vec![
        el().key("ask-away")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.45))
            .on_press(|s: &mut State| s.ask = None)
            .on_back_gesture(|s: &mut State, event, _| {
                if matches!(event, BackGestureEvent::Committed) {
                    s.ask = None;
                }
                true
            }),
        col()
            .key("ask")
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .px(16.0)
            .pt(22.0)
            .pb(16.0)
            .gap(12.0)
            .radius(22.0)
            .fill(t.card)
            .transition(rising())
            .child(text(title).font(TITLE).color(t.text))
            .child(soft(t, words))
            .child(yes.on_press(move |s: &mut State| s.confirm(ask)))
            .child(quiet_button(t, "cancel", no).on_press(|s: &mut State| s.ask = None)),
    ]
}
