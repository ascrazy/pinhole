//! Signing in with OpenStreetMap, and the page about the mapper.

use osm_companion_api::Walk;
use pinhole_design::{
    Alert, BODY, CARD_RADIUS, COMPACT_HEIGHT, Confirmation, Effect, HEADING, MARGIN, NAME, SMALL,
    TITLE, TOP_GAP, Theme, alert, alert_height, arrow, breaking, button, centered, icons::LOGO,
    portrait, quiet_button, soft,
};
use rune::{Align, Color, El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::Spinner;

use super::{back, message_room, messages};
use crate::{
    app::{APP_NAME, Ask, Me, State, Ui},
    labels::count,
    session::Trouble,
};

/// Room for what went wrong with signing in.
const PROBLEM: f32 = 60.0;
const DENIED: &str = "Pinhole needs your permission to send what you check.";
const EXPIRED: &str = "That took too long. Please sign in again.";
const LOG_OUT: &str = "https://www.openstreetmap.org/logout";

/// Opens the account from the home screen.
pub fn opener(s: &State, t: &Theme) -> Option<El> {
    let Me::In(name) = &s.me else { return None };
    Some(
        el().key("account")
            .label(format!("Account of {name}"))
            .size(44.0, 44.0)
            .center()
            .press_scale(0.94)
            .child(portrait(t, name, 40.0))
            .on_press(|s: &mut State, tx: &mut Tx| s.open_account(tx)),
    )
}

/// The first page for someone who is not signed in.
pub fn sign_in(s: &State, ui: &Ui, trouble: Option<&Trouble>) -> El {
    let t = &ui.theme;
    let middle = col().w_full().grow(1.0).gap(14.0).center();
    // Not on the whole page, because `view` sets the space around that.
    let foot = col().w_full().pb(MARGIN).gap(10.0).items_center();
    let (middle, hints, foot) = if let Some(Trouble::NotInvited(name)) = trouble {
        (
            middle
                .key("not-invited")
                .child(portrait(t, name, 84.0))
                .child(centered(t, format!("Hi, {name}"), TITLE).color(t.text))
                .child(centered(
                    t,
                    "Pinhole is invite-only for now. Your OpenStreetMap account isn't on the list yet.",
                    BODY,
                )),
            None,
            foot.child(
                button(t, "sign-in", "Check again")
                    .on_press(|s: &mut State| s.sign_in()),
            )
            .child(quiet_button(t, "other-account", "Use another account", t.text_secondary).on_press(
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
            Some(Trouble::Denied) => Some(DENIED.to_owned()),
            Some(Trouble::Expired) => Some(EXPIRED.into()),
            Some(Trouble::Failed(why)) => Some(format!("Signing in did not work: {why}")),
        };
        let words = words.map(|words| {
            let words = alert(t, Alert::Error, words).key("sign-in-problem");
            if t.size.is_large() {
                return words;
            }
            col()
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                // Hides what a very long text reaches.
                .fill(t.bg)
                .child(words)
        });
        // There is always room for the usual ones, which are two lines of normal text. A longer text
        // grows upwards, and moves nothing.
        let usual = [DENIED, EXPIRED].map(|words| alert_height(t, words, ui.width - 32.0));
        let room = usual.into_iter().fold(PROBLEM, f32::max);
        let problem = if t.size.is_large() {
            // The page is full already, so it grows downwards instead.
            col().w_full().min_h(room).justify_end().children(words)
        } else {
            el().w_full().h(room).children(words)
        };
        let hint = "An AI service reads your photos. Other mappers can't see them. What you send to \
                    the map is public, under your OpenStreetMap name.";
        (
            middle
                .key("sign-in-page")
                .child(icon(&LOGO, 104.0))
                .child(text(APP_NAME).font(t.font(HEADING)).color(t.text))
                .child(centered(
                    t,
                    "Photograph shop doors on a walk, and turn them into pins on OpenStreetMap.",
                    BODY,
                )),
            Some([problem, centered(t, hint, SMALL)]),
            foot.child(
                button(t, "sign-in", "Sign in with OpenStreetMap")
                    .on_press(|s: &mut State| s.sign_in()),
            ),
        )
    };
    // Large text can need more than the screen. The buttons stay on it.
    let words = col()
        .key("sign-in-words")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .w_full()
                .min_h_frac(1.0)
                .child(middle)
                .children(hints.map(|hints| {
                    let below = col().w_full().pb(10.0).gap(10.0).items_center();
                    below.children(hints)
                })),
        );
    col()
        .w_full()
        .h_full()
        .px(16.0)
        .child(words)
        .child(foot)
        .child(
            col()
                .pin(Some(16.0), Some(ui.top + 16.0), Some(16.0), None)
                .child(messages(s, ui, "sign-in", true)),
        )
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
    let again =
        button(t, "sign-in-again", "Sign in again").min_h(t.size.high(COMPACT_HEIGHT, NAME));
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
                    .child(again.on_press(|s: &mut State| s.sign_in())),
            ),
    )
}

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let Me::In(name) = &s.me else { return el() };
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
    let profile = s
        .account
        .as_ref()
        .and_then(|account| account.profile_url.clone());
    let head = head.children(profile.map(|address| {
        el().key("profile")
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
            .on_press(move |s: &mut State, tx: &mut Tx| s.browse(&address, tx))
    }));
    let edits = card().child(
        row()
            .key("open-edits")
            .label("Your edits")
            .w_full()
            .min_h(t.size.high(54.0, NAME))
            .px(14.0)
            .items_center()
            .justify_between()
            .child(text("Your edits").font(t.font(NAME)).color(t.text))
            .child(arrow(t))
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
                breaking(t, row())
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(text("Photos in 24 hours").font(t.font(NAME)).color(t.text))
                    .child(text(words).font(t.font(BODY)).color(t.text_secondary)),
            )
            .child(bar)
    });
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
            action(
                "delete-account",
                "Delete my account and photos",
                t.danger_text,
            )
            .on_press(|s: &mut State| s.ask(Ask::Delete)),
        );
    let page = col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .child(row().w_full().child(back(t, "account", "Walks")))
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
                .children(refused(s, t))
                .child(edits)
                .children(used)
                .child(ways_out)
                .child(
                    text("Deleting removes your walks and photos from Pinhole. Your edits stay on OpenStreetMap.")
                        .font(t.font(SMALL))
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
                .pin(Some(MARGIN), None, Some(MARGIN), Some(MARGIN))
                .child(messages(s, ui, "account", true)),
        )
        .children(question(s, ui, name))
}

/// What OpenStreetMap's licence and its trademark policy ask an app to say.
fn about_the_map(t: &Theme) -> El {
    let small = |words: &str| {
        text(words.to_owned())
            .font(t.font(SMALL))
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
                        .color(t.action_text),
                )
                .on_press(|s: &mut State, tx: &mut Tx| s.browse(super::COPYRIGHT, tx)),
        )
        .child(small(
            "OpenStreetMap is a trademark of the OpenStreetMap Foundation, and is used with their \
             permission. Pinhole is not endorsed by or affiliated with the OpenStreetMap Foundation.",
        ))
}

/// Asks before signing out or deleting the account.
fn question(s: &State, ui: &Ui, name: &str) -> Vec<El> {
    let Some(ask) = &s.ask else { return Vec::new() };
    let asked = match ask {
        Ask::SignOut => {
            let (left, decided) = (s.waiting_photos(), s.stranded());
            let are = |n| if n == 1 { "is" } else { "are" };
            let photos = (left > 0)
                .then(|| format!("{} {} not uploaded yet. ", count(left, "photo"), are(left)));
            let decisions = (decided > 0)
                .then(|| format!("What you decided about {} is not saved on the server yet. ", count(decided, "photo")));
            let they = if left + decided == 1 || left == 0 { "It stays" } else { "They stay" };
            let words = if left + decided == 0 {
                format!("Your walks and photos are here again when you sign in as {name}.")
            } else {
                format!(
                    "{}{}{they} on this phone until you sign in as {name} again.",
                    photos.unwrap_or_default(),
                    decisions.unwrap_or_default(),
                )
            };
            Confirmation {
                title: "Sign out?",
                words,
                confirm: "Sign out",
                cancel: "Stay signed in",
                effect: Effect::Plain,
            }
        }
        Ask::Delete => Confirmation {
            title: "Delete everything?",
            words: "All your walks and photos are deleted from Pinhole, also those that you have not checked yet. \
                    This cannot be undone. Your edits stay on OpenStreetMap."
                .to_owned(),
            confirm: "Delete my account and photos",
            cancel: "Keep my account",
            effect: Effect::Destroy,
        },
        // The page of the photo asks these.
        Ask::Publish(_) | Ask::Remove(_) => return Vec::new(),
    };
    super::ask(ui, ask, asked)
}
