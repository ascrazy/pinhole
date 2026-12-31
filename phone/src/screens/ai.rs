//! The AIs that a mapper can use: which ones are on, which one comes first, how they are doing, and why photos
//! wait for them.

use chrono::{DateTime, NaiveDateTime, TimeDelta};
use pinhole_design::{
    Alert, BODY, CARD_RADIUS, Confirmation, Effect, NAME, SMALL, TITLE, Theme, alert, button,
    drawer, half,
    icons::{CHATGPT, LOGO},
    loading, quiet_button, small, soft,
};
use rune::{El, Tx, col, el, icon, row, text};

use super::settings::{self, BLOCK_GAP, actions, block, line, section, sign_in, title};
use crate::{
    ai::{Ai, Choice},
    app::{Ask, State, Ui},
    chatgpt::{Plan, Stop, USAGE_PAGE, sign_in::Problem},
    labels::count,
    sign::Pause,
};

const CONNECT: &str = "Continue with ChatGPT";
const LIMIT: &str = "Your ChatGPT plan has reached its limit, or the one you set for Pinhole. Codex and other \
                     apps count, too.";
const TURN_OFF: &str = "Turn off and clear data";

/// What the clock of this phone shows at a time in milliseconds since 1970.
fn clock(at: i64) -> Option<NaiveDateTime> {
    let offset = rune::LocalTime::at(at).offset;
    let time = DateTime::from_timestamp_millis(at)?.naive_utc();
    time.checked_add_signed(TimeDelta::seconds(offset.into()))
}

/// "15:40", or "Friday 15:40" if that is not today.
fn time_words(at: i64, now: i64) -> Option<String> {
    let (at, now) = (clock(at)?, clock(now)?);
    let format = if at.date() == now.date() {
        "%H:%M"
    } else {
        "%A %H:%M"
    };
    Some(at.format(format).to_string())
}

/// About when a limit ends, if that is known.
pub(crate) fn until(stop: Stop) -> Option<String> {
    let Stop::Limit { until, .. } = stop else {
        return None;
    };
    let now = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default();
    let now = i64::try_from(now.as_millis()).unwrap_or_default();
    until
        .filter(|until| *until > now)
        .and_then(|until| time_words(until, now))
}

fn stop_words(stop: Stop) -> String {
    match stop {
        Stop::Limit { .. } => {
            let goes_on = match until(stop) {
                Some(time) => format!("Photos wait until about {time}."),
                None => {
                    "Photos wait, and Pinhole tries again every 15 minutes while it is open.".into()
                }
            };
            format!("{LIMIT} {goes_on}")
        }
        Stop::Ended => "Your ChatGPT sign-in has ended, so photos wait. Sign in again, or use \
                        Pinhole AI first."
            .into(),
        Stop::NotAllowed => {
            "OpenAI does not let this ChatGPT account use its plan in other apps, so \
                             photos wait."
                .into()
        }
        Stop::Unsupported => {
            "Your ChatGPT plan does not offer what Pinhole needs to read photos, so they \
                              wait."
                .into()
        }
    }
}

/// Why photos wait for the plan, if they do.
pub(super) fn why(plan: &Plan) -> Option<String> {
    let unreachable = "OpenAI cannot be reached from this phone. Pinhole keeps trying.";
    let stop = plan.stop.map(stop_words);
    stop.or_else(|| plan.is_unreachable.then(|| unreachable.into()))
}

fn problem_words(problem: Problem) -> &'static str {
    match problem {
        Problem::Denied => "You did not allow it, so ChatGPT is not connected.",
        Problem::WithoutPlan => {
            "You signed in, but did not let Pinhole use your plan, or your plan does not include that."
        }
        Problem::OtherAccount => {
            "That is another ChatGPT account than before. To use it, choose \"Use another ChatGPT account\"."
        }
        Problem::TooLate => "The browser did not come back in time. Please try again.",
        Problem::Unreachable => "OpenAI could not be reached. Check the connection and try again.",
        Problem::Failed => "Signing in to ChatGPT did not work. Please try again.",
    }
}

fn ask(question: Ask) -> impl Fn(&mut State) + 'static {
    move |s: &mut State| s.ask(question.clone())
}

/// The AIs, for the settings. The one that comes first is at the top.
pub(super) fn blocks(s: &State, ui: &Ui) -> Vec<El> {
    let t = &ui.theme;
    let about = match s.used_ai() {
        None => "Without one, you say what is on each sign yourself.",
        Some(_) if has_both(s) => "The first one reads your photos and finds their places.",
        Some(_) => "Reads your photos and finds their places.",
    };
    let mut all = vec![section(t, "AI", Some(about)).key("ai")];
    all.extend(s.ai.order().into_iter().map(|ai| match ai {
        Ai::Pinhole => pinhole(s, ui),
        Ai::ChatGpt => chatgpt(s, ui),
    }));
    all
}

fn has_both(s: &State) -> bool {
    s.has_pinhole && s.plan.plan.is_some()
}

/// Puts an AI first, if it is the second one of two that are connected.
fn use_first(s: &State, t: &Theme, ai: Ai) -> Option<El> {
    let is_second = has_both(s) && s.ai.first != ai;
    is_second.then(|| {
        el().key("ai-use-first")
            .label(format!("Use {} first", ai.name()))
            .min_h(t.size.high(44.0, BODY))
            .px(4.0)
            .center()
            .press_scale(0.98)
            .child(text("Use first").font(t.font(BODY)).color(t.action_text))
            .on_press(move |s: &mut State| s.choose_ai(Choice { first: ai }))
    })
}

/// The logo and the name, with a line about how it is, and what can be done with it at the end.
fn heading(s: &State, t: &Theme, ai: Ai, words: &str, end: Option<El>) -> El {
    let logo = match ai {
        Ai::Pinhole => icon(&LOGO, 32.0),
        Ai::ChatGpt => icon(&CHATGPT, 28.0).color(t.text),
    };
    let can_go_on = ai == Ai::Pinhole || s.plan.plan.as_ref().is_some_and(|p| p.stop.is_none());
    let color = if can_go_on && s.used_ai() == Some(ai) {
        t.done_text
    } else {
        t.text_secondary
    };
    settings::heading(t, logo, ai.name(), line(t, words, color), end)
}

/// For about how many photos the budget is enough, and what that means.
fn budget_words(left: u32) -> (String, &'static str) {
    if left == 0 {
        let about = "To go on, use your own ChatGPT plan. You can still choose places yourself, and publish.";
        return ("Free photos used up".into(), about);
    }
    let left = count(left as usize, "free photo");
    (format!("About {left} left"), "They do not renew.")
}

fn pinhole(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let block = block(t, "ai-pinhole");
    if !s.has_pinhole {
        let words = "A few photos for free, no account";
        if s.is_activating {
            return block
                .child(heading(s, t, Ai::Pinhole, words, None))
                .child(loading(t, &ui.kit, "Activating…").key("activating"));
        }
        let activate = text("Activate").font(t.font(BODY)).color(t.action_text);
        let row = heading(s, t, Ai::Pinhole, words, Some(activate))
            .key("activate")
            .label("Activate Pinhole AI")
            .press_scale(0.99)
            .on_press(ask(Ask::Activate));
        return block.child(row);
    }
    let words = match s.used_ai() {
        Some(Ai::Pinhole) => "In use",
        _ => "Active, but ChatGPT comes first",
    };
    let budget = s.device.as_ref().map(|device| {
        let left = device.photos_left;
        let share = left as f32 / device.photos_limit.max(1) as f32;
        let (words, about) = budget_words(left);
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
        let budget = col().key("budget").w_full().gap(8.0).child(soft(t, words));
        let code = small(t, format!("Code of this phone: {}", device.code)).key("phone-code");
        budget.child(bar).child(small(t, about)).child(code)
    });
    // As wide as the card, like the two of the other cards together.
    let off = row().w_full().child(
        half(t, "deactivate", TURN_OFF)
            .fill(t.control_track)
            .on_press(ask(Ask::Deactivate)),
    );
    block
        .child(heading(
            s,
            t,
            Ai::Pinhole,
            words,
            use_first(s, t, Ai::Pinhole),
        ))
        .children(budget)
        .child(off)
}

fn chatgpt(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let problem = s.plan.problem.filter(|_| !s.plan.is_connecting);
    let problem =
        problem.map(|problem| alert(t, Alert::Error, problem_words(problem)).key("plan-problem"));
    let block = block(t, "ai-chatgpt");
    if let Some(plan) = &s.plan.plan {
        let words = match (plan.stop, s.used_ai()) {
            (Some(_), _) => "Cannot be used right now",
            (None, Some(Ai::ChatGpt)) => "In use, with your own plan",
            (None, _) => "Connected, but Pinhole AI comes first",
        };
        return block
            .child(heading(
                s,
                t,
                Ai::ChatGpt,
                words,
                use_first(s, t, Ai::ChatGpt),
            ))
            .children(problem)
            .children(connected(t, plan, s.plan.is_connecting, ui));
    }
    let words = "Uses your own plan";
    if s.plan.is_connecting {
        return block
            .child(heading(s, t, Ai::ChatGpt, words, None))
            .children(waiting(t, ui));
    }
    let row = heading(s, t, Ai::ChatGpt, words, Some(sign_in(t)))
        .key("plan-connect")
        .label("Sign in with ChatGPT")
        .press_scale(0.99)
        .on_press(ask(Ask::ConnectPlan(false)));
    let is_other = s.plan.problem == Some(Problem::OtherAccount);
    block
        .child(row)
        .children(problem)
        .children(is_other.then(|| another(t)))
}

/// While the browser is open.
fn waiting(t: &Theme, ui: &Ui) -> [El; 2] {
    let give_up = |s: &mut State| s.send(crate::worker::Command::GiveUpPlan);
    [
        loading(t, &ui.kit, "Waiting for your browser…").key("plan-waits"),
        quiet_button(t, "plan-give-up", "Cancel", t.text_secondary).on_press(give_up),
    ]
}

fn another(t: &Theme) -> El {
    let words = "Use another ChatGPT account";
    quiet_button(t, "plan-another", words, t.text_secondary).on_press(ask(Ask::ConnectPlan(true)))
}

/// In one line, so a long one has dots in its middle. A tap copies all of it.
fn account_id(t: &Theme, id: &str) -> El {
    let words = |words: String| text(words).font(t.font(SMALL)).color(t.text_secondary);
    // A finger needs more than this line. It gets the space around it, which stays as it is.
    let below = BLOCK_GAP;
    let above = (44.0 - t.size.line(SMALL) - below).max(0.0);
    row()
        .key("account-id")
        .label("Copy account ID")
        .w_full()
        .gap(4.0)
        .pt(above)
        .mt(-above)
        .pb(below)
        .mb(-below)
        .press_scale(0.99)
        .child(words("Account ID:".into()))
        .child(words(id.to_owned()).shrink().min_w(0.0).truncate_middle())
        .on_press(|s: &mut State, tx: &mut Tx| s.copy_account_id(tx))
}

/// Whose plan it is, what is wrong with it, and what can be done.
fn connected(t: &Theme, plan: &Plan, is_connecting: bool, ui: &Ui) -> Vec<El> {
    let usage = |s: &mut State, tx: &mut Tx| s.browse(USAGE_PAGE, tx);
    let again = |s: &mut State| s.send(crate::worker::Command::TryPlanAgain);
    let email = text(plan.email.clone()).font(t.font(BODY)).color(t.text);
    let mut all = vec![
        col()
            .key("plan-account")
            .w_full()
            .gap(2.0)
            .child(email.w_full().wrap_anywhere())
            .child(account_id(t, &plan.account_id)),
    ];
    // A limit ends by itself.
    let kind = match plan.stop {
        None | Some(Stop::Limit { .. }) => Alert::Warning,
        Some(_) => Alert::Error,
    };
    all.extend(why(plan).map(|words| alert(t, kind, words).key("plan-stop")));
    match plan.stop {
        Some(Stop::Ended) if is_connecting => all.extend(waiting(t, ui)),
        Some(Stop::Ended) => {
            all.push(button(t, "plan-connect", CONNECT).on_press(ask(Ask::ConnectPlan(false))));
            all.push(another(t));
        }
        Some(_) => {
            all.push(quiet_button(t, "plan-try-again", "Try again", t.action_text).on_press(again))
        }
        None => {}
    }
    all.push(actions(
        t,
        [
            half(t, "plan-usage", "Manage usage").on_press(usage),
            half(t, "plan-disconnect", "Disconnect").on_press(ask(Ask::DisconnectPlan)),
        ],
    ));
    all
}

/// What has to be clear before a plan is connected: OpenAI wants an express consent to use in the
/// background.
pub(super) fn connect_question() -> Confirmation<'static> {
    Confirmation {
        title: "Use your ChatGPT plan?",
        words: "Pinhole will send your photos to OpenAI by itself, also in the background. OpenAI also \
                gets what each sign says and which businesses are nearby. All of it counts against your \
                ChatGPT plan. Photos that are already waiting are sent, too."
            .into(),
        confirm: CONNECT,
        cancel: "Not now",
        effect: Effect::Plain,
    }
}

/// What has to be clear before any photo goes to our server.
pub(super) fn activate_question() -> Confirmation<'static> {
    Confirmation {
        title: "Activate Pinhole AI?",
        words: "Pinhole will send photos that are not read yet to an AI, through its own server and also in the \
                background. The AI also gets what each sign says and which businesses are nearby. A few photos \
                are free on each phone. To count them, the server keeps a code for this phone, but not who you are."
            .into(),
        confirm: "Activate",
        cancel: "Not now",
        effect: Effect::Plain,
    }
}

/// The server only accepts phones whose Android nobody has changed.
pub(super) fn not_accepted() -> Confirmation<'static> {
    Confirmation {
        title: "Pinhole AI does not work here",
        words: "It needs a locked phone with its original Android, because free photos are counted for each phone. \
                Everything else works on this one."
            .into(),
        confirm: "Use ChatGPT instead",
        cancel: "OK",
        effect: Effect::Plain,
    }
}

/// Which AI should read a photo that the mapper checks by hand. Both lead to more than a tap can promise.
pub(super) fn reader(ui: &Ui, ticket_id: &str) -> Vec<El> {
    let t = &ui.theme;
    let choice = |ai: Ai, key: &str, sign: El, about: &str| {
        let id = ticket_id.to_owned();
        row()
            .key(key.to_owned())
            .label(format!("{}. {about}", ai.name()))
            .w_full()
            .min_h(t.size.high(64.0, NAME))
            .px(14.0)
            .py(8.0)
            .gap(12.0)
            .items_center()
            .radius(CARD_RADIUS)
            .fill(t.control_track)
            .press_scale(0.99)
            .child(el().size(32.0, 32.0).center().child(sign))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(title(t, ai.name()))
                    .child(small(t, about.to_owned())),
            )
            .on_press(move |s: &mut State| s.read_with(ai, &id))
    };
    let words = "An AI finds the place, and suggests what to change. What you entered yourself stays. It reads this \
                 photo first, and then your others that you have not touched yet.";
    let heading = "Which AI should read it?";
    let head = text(heading).font(t.font(TITLE)).color(t.text);
    let content = vec![
        head.w_full().wrap(),
        soft(t, words),
        choice(
            Ai::ChatGpt,
            "reader-chatgpt",
            icon(&CHATGPT, 28.0).color(t.text),
            "Uses your own ChatGPT plan",
        ),
        choice(
            Ai::Pinhole,
            "reader-pinhole",
            icon(&LOGO, 32.0),
            "A few photos for free, no account",
        ),
        quiet_button(t, "cancel", "Not now", t.text_secondary)
            .on_press(|s: &mut State, tx: &mut Tx| s.decline(tx)),
    ];
    let close = |s: &mut State, tx: &mut Tx| s.decline(tx);
    drawer(t, "reader", ui.bottom, heading, close, content)
}

/// What the mapper can do about a pause, if waiting is not enough.
pub(super) fn way_on(s: &State, pause: &Pause) -> Option<&'static str> {
    match pause {
        Pause::UsedUp if s.plan.plan.is_some() => Some("Use ChatGPT first"),
        Pause::UsedUp => Some("Use ChatGPT"),
        Pause::Plan(Stop::Ended) => Some("Sign in again"),
        Pause::Plan(Stop::NotAllowed | Stop::Unsupported) => Some("Try again"),
        Pause::Plan(Stop::Limit { .. }) | Pause::Trouble(_) => None,
    }
}

/// Why no photo is read for now, for the panel in the inbox.
pub(super) fn pause_words(pause: &Pause) -> String {
    let by_hand = "Until then, you can check photos yourself.";
    match pause {
        Pause::UsedUp => {
            "Your free photos are used up. Check these yourself, or let ChatGPT read them.".into()
        }
        Pause::Plan(stop @ Stop::Limit { .. }) if until(*stop).is_some() => {
            format!("{LIMIT} {by_hand}")
        }
        Pause::Plan(stop) => format!("{} {by_hand}", stop_words(*stop)),
        Pause::Trouble(why) => format!("{why} {by_hand}"),
    }
}

/// Why this photo is not read for now, and what helps.
pub(super) fn why_paused(s: &State, ui: &Ui, ticket_id: &str) -> Vec<El> {
    let Some(pause) = s.pause() else {
        return Vec::new();
    };
    let title = match &pause {
        Pause::UsedUp => "No free photos left",
        Pause::Plan(Stop::Limit { .. }) => "ChatGPT is at its limit",
        Pause::Plan(_) => "ChatGPT cannot read this now",
        Pause::Trouble(_) => "The AI cannot read this now",
    };
    let words = if pause == Pause::UsedUp {
        "Pinhole AI reads a few photos for free on each phone, and they do not renew. With ChatGPT, this photo is \
         read first. You can also check it yourself, as without an AI."
            .into()
    } else {
        pause_words(&pause)
    };
    if let Some(way) = way_on(s, &pause) {
        let asked = Confirmation {
            title,
            words,
            confirm: way,
            cancel: "Check it myself",
            effect: Effect::Plain,
        };
        return super::ask(ui, &Ask::Paused(ticket_id.to_owned()), asked);
    }
    let t = &ui.theme;
    let head = text(title).font(t.font(TITLE)).color(t.text);
    let content = vec![
        head.w_full().wrap(),
        soft(t, words),
        button(t, "confirm", "OK").on_press(|s: &mut State, tx: &mut Tx| s.decline(tx)),
    ];
    let close = |s: &mut State, tx: &mut Tx| s.decline(tx);
    drawer(t, "ask", ui.bottom, title, close, content)
}

/// Asks before an AI is disconnected, or ours turned off. None if the question is another one.
pub(super) fn question(s: &State, ask: &Ask) -> Option<Confirmation<'static>> {
    let waits = "Photos that are not read yet are then for you to check without an AI.";
    let other = |ai: &str| format!("{ai} then reads your photos, also those that wait now.");
    let without_ours = match s.plan.plan {
        Some(_) => other("ChatGPT"),
        None => waits.into(),
    };
    let disconnect = |title, words| Confirmation {
        title,
        words,
        confirm: "Disconnect",
        cancel: "Keep it connected",
        effect: Effect::Plain,
    };
    Some(match ask {
        Ask::DisconnectPlan if s.has_pinhole => {
            disconnect("Disconnect ChatGPT?", other("Pinhole AI"))
        }
        Ask::DisconnectPlan => disconnect("Disconnect ChatGPT?", waits.into()),
        Ask::Deactivate => Confirmation {
            title: "Turn off Pinhole AI?",
            words: format!(
                "{without_ours} Pinhole's server deletes the answers that it still has. It keeps only a code for this \
                 phone and how much was used, so the free photos do not start again."
            ),
            confirm: TURN_OFF,
            cancel: "Keep it on",
            effect: Effect::Plain,
        },
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_says_until_when_if_that_is_known() {
        let (hour, day) = (60 * 60 * 1000, 24 * 60 * 60 * 1000);
        // Noon somewhere in the world, so today does not end within the hour.
        let noon = 1_800_000_000_000 / day * day + 12 * hour;
        let noon = noon - i64::from(rune::LocalTime::at(noon).offset) * 1000;
        assert_eq!(time_words(noon + hour, noon).unwrap(), "13:00");
        assert!(time_words(noon + day, noon).unwrap().ends_with("day 12:00"));
        let words = |until| stop_words(Stop::Limit { until, again_at: 0 });
        assert!(words(None).contains("every 15 minutes"));
        assert!(words(Some(1)).contains("every 15 minutes"), "it is over");
    }
}
