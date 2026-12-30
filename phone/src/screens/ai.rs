//! The AIs that a mapper can use: which ones are on, which one comes first, how they are doing, and why photos
//! wait for them.

use chrono::{DateTime, NaiveDateTime, TimeDelta};
use pinhole_design::{
    Alert, BODY, CARD_RADIUS, Confirmation, Effect, NAME, SMALL, TITLE, Theme, alert, breaking,
    button, drawer, half,
    icons::{CHATGPT, LOGO, UP},
    loading, quiet_button, small, soft,
};
use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{ControlSize, Switch};

use crate::{
    ai::{Ai, Choice},
    app::{Ask, State, Ui},
    chatgpt::{Plan, Stop, USAGE_PAGE, sign_in::Problem},
    labels::count,
};

const CONNECT: &str = "Continue with ChatGPT";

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

fn stop_words(stop: Stop) -> String {
    match stop {
        Stop::Limit { until, .. } => {
            let now = std::time::SystemTime::UNIX_EPOCH
                .elapsed()
                .unwrap_or_default();
            let now = i64::try_from(now.as_millis()).unwrap_or_default();
            let until = until
                .filter(|until| *until > now)
                .and_then(|until| time_words(until, now));
            let goes_on = match until {
                Some(time) => format!("Photos wait until about {time}."),
                None => {
                    "Photos wait, and Pinhole tries again every 15 minutes while it is open.".into()
                }
            };
            format!(
                "Your ChatGPT plan has reached its limit, or the one you set for Pinhole. Codex and other \
                 apps count, too. {goes_on}"
            )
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

/// The AIs, for the page about the mapper. The one that comes first is at the top.
pub(super) fn blocks(s: &State, ui: &Ui) -> Vec<El> {
    let t = &ui.theme;
    let has_both = s.ai.is_pinhole_on && s.plan.plan.is_some();
    let about = match s.used_ai() {
        None => "Without one, you say what is on each sign yourself.",
        Some(_) if has_both => "The first one reads your photos and finds their places.",
        Some(_) => "Reads your photos and finds their places.",
    };
    let head = col().key("ai").w_full().px(14.0).pt(8.0).gap(2.0);
    let mut all = vec![head.child(title(t, "AI")).child(small(t, about))];
    for (n, ai) in s.ai.order().into_iter().enumerate() {
        let block = match ai {
            Ai::Pinhole => pinhole(s, ui),
            Ai::ChatGpt => chatgpt(s, ui),
        };
        all.push(block.children((has_both && n > 0).then(|| use_first(s, t, ai))));
    }
    all
}

fn use_first(s: &State, t: &Theme, ai: Ai) -> El {
    let choice = Choice { first: ai, ..s.ai };
    row()
        .key("ai-use-first")
        .label(format!("Use {} first", ai.name()))
        .w_full()
        .min_h(t.size.high(44.0, BODY))
        .gap(6.0)
        .center()
        .press_scale(0.98)
        .child(icon(&UP, 16.0).color(t.action_text))
        .child(text("Use first").font(t.font(BODY)).color(t.action_text))
        .on_press(move |s: &mut State| s.choose_ai(choice))
}

fn title(t: &Theme, words: &str) -> El {
    text(words.to_owned())
        .font(t.font(NAME))
        .color(t.text)
        .w_full()
        .wrap()
}

fn block(t: &Theme, key: &str) -> El {
    let block = col().key(key.to_owned()).w_full().padding(14.0).gap(10.0);
    block.radius(CARD_RADIUS).fill(t.card)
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
    let line = text(words.to_owned()).font(t.font(SMALL)).color(color);
    let names = col().grow(1.0).min_w(0.0).gap(1.0);
    row()
        .w_full()
        .min_h(40.0)
        .gap(12.0)
        .items_center()
        .child(el().size(32.0, 32.0).center().child(logo))
        .child(names.child(title(t, ai.name())).child(line.w_full().wrap()))
        .children(end)
}

/// For about how many photos the budget is enough, and what that means.
fn budget_words(left: u32) -> (String, &'static str) {
    if left == 0 {
        let about = "New photos wait until whoever runs this server gives you more. You can still choose \
                     places and publish.";
        return ("Budget used up".into(), about);
    }
    let left = count(left as usize, "photo");
    (format!("About {left} left"), "This budget does not renew.")
}

fn pinhole(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let is_on = s.ai.is_pinhole_on;
    if !s.has_pinhole {
        // The switch would promise something that needs more than a tap.
        let sign_in = text("Sign in").font(t.font(BODY)).color(t.action_text);
        let words = "By invitation for now";
        let row = heading(s, t, Ai::Pinhole, words, Some(sign_in))
            .key("pinhole-sign-in")
            .label("Sign in to use Pinhole AI")
            .press_scale(0.99)
            .on_press(|s: &mut State| s.use_pinhole(None));
        return block(t, "ai-pinhole").child(row);
    }
    let words = match (is_on, s.used_ai()) {
        (false, _) => "Off",
        (true, Some(Ai::Pinhole)) => "In use",
        (true, _) => "On, but ChatGPT comes first",
    };
    let choice = Choice {
        is_pinhole_on: !is_on,
        ..s.ai
    };
    let switch = Switch::new(is_on)
        .key("pinhole-switch")
        .label(Ai::Pinhole.name())
        .hide_label()
        .control_size(ControlSize::Large)
        .track_on_color(t.done)
        .on_toggle(move |s: &mut State| s.choose_ai(choice))
        .build(&ui.kit);
    let budget = s.account.as_ref().filter(|_| is_on).and_then(|account| {
        let left = account.photos_left?;
        let share = left as f32 / account.photos_limit.max(1) as f32;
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
        Some(budget.child(bar).child(small(t, about)))
    });
    block(t, "ai-pinhole")
        .child(heading(s, t, Ai::Pinhole, words, Some(switch)))
        .children(budget)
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
            .child(heading(s, t, Ai::ChatGpt, words, None))
            .children(problem)
            .children(connected(t, plan, s.plan.is_connecting, ui));
    }
    let words = "Uses your own plan";
    if s.plan.is_connecting {
        return block
            .child(heading(s, t, Ai::ChatGpt, words, None))
            .children(waiting(t, ui));
    }
    let sign_in = text("Sign in").font(t.font(BODY)).color(t.action_text);
    let row = heading(s, t, Ai::ChatGpt, words, Some(sign_in))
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

/// Whose plan it is, what is wrong with it, and what can be done.
fn connected(t: &Theme, plan: &Plan, is_connecting: bool, ui: &Ui) -> Vec<El> {
    let usage = |s: &mut State, tx: &mut Tx| s.browse(USAGE_PAGE, tx);
    let again = |s: &mut State| s.send(crate::worker::Command::TryPlanAgain);
    let email = text(plan.email.clone()).font(t.font(BODY)).color(t.text);
    let id = text(format!("Account ID: {}", plan.account_id)).font(t.font(SMALL));
    let mut all = vec![
        col()
            .key("plan-account")
            .w_full()
            .gap(2.0)
            .child(email.w_full().wrap_anywhere())
            .child(id.color(t.text_secondary).w_full().wrap_anywhere()),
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
    let action = |key: &str, words: &str| half(t, key, words).fill(t.control_track);
    all.push(
        breaking(t, row())
            .w_full()
            .gap(8.0)
            .child(action("plan-usage", "Manage usage").on_press(usage))
            .child(action("plan-disconnect", "Disconnect").on_press(ask(Ask::DisconnectPlan))),
    );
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

/// What has to be clear before our server hears who the mapper is.
pub(super) fn join_question(is_signed_in: bool) -> Confirmation<'static> {
    let asks = if is_signed_in {
        "OpenStreetMap asks you once more, because that server has to know who you are. It cannot edit in your name."
    } else {
        "You sign in with OpenStreetMap, because that server has to know who you are. It cannot edit in your name. \
         Only this phone can, when you publish."
    };
    Confirmation {
        title: "Use Pinhole AI?",
        words: format!(
            "It is by invitation for now, and has a small budget. Photos that are not read yet go through Pinhole's \
             server to an AI. {asks}"
        ),
        confirm: "Continue with OpenStreetMap",
        cancel: "Not now",
        effect: Effect::Plain,
    }
}

/// Which AI should read a photo that the mapper checks by hand. Both lead to more than a tap can promise.
pub(super) fn reader(s: &State, ui: &Ui, ticket_id: &str) -> Vec<El> {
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
    let ours = if s.has_pinhole {
        "From Pinhole, with a small budget"
    } else {
        "From Pinhole, by invitation for now"
    };
    let words = "An AI finds the place, and suggests what to change. What you entered yourself stays. It also reads \
                 your other photos that you have not touched yet.";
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
        choice(Ai::Pinhole, "reader-pinhole", icon(&LOGO, 32.0), ours),
        quiet_button(t, "cancel", "Not now", t.text_secondary)
            .on_press(|s: &mut State, tx: &mut Tx| s.decline(tx)),
    ];
    let close = |s: &mut State, tx: &mut Tx| s.decline(tx);
    drawer(t, "reader", ui.bottom, heading, close, content)
}

pub(super) fn disconnect_question(is_pinhole_on: bool) -> Confirmation<'static> {
    Confirmation {
        title: "Disconnect ChatGPT?",
        words: if is_pinhole_on {
            "Pinhole AI then reads your photos, also those that wait now.".into()
        } else {
            "Photos that are not read yet are then for you to check without an AI.".into()
        },
        confirm: "Disconnect",
        cancel: "Keep it connected",
        effect: Effect::Plain,
    }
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
