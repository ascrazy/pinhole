//! The mapper's own ChatGPT plan: connecting it, how it is doing, and why photos wait for it.

use chrono::{DateTime, NaiveDateTime, TimeDelta};
use pinhole_design::{
    Alert, BODY, CARD_RADIUS, Confirmation, Effect, NAME, Theme, alert, breaking, button, half,
    loading, quiet_button, small, soft,
};
use rune::{El, Tx, col, row, text};

use crate::{
    app::{Ask, State, Ui},
    chatgpt::{Plan, Stop, USAGE_PAGE, View, sign_in::Problem},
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
        Stop::Ended => {
            "Your ChatGPT sign-in has ended, so photos wait. Sign in again, or disconnect \
                        ChatGPT to use Pinhole's AI budget."
                .into()
        }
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

/// About the plan, for the page about the mapper. None for those who may not connect one.
pub(super) fn card(s: &State, ui: &Ui) -> Option<El> {
    let t = &ui.theme;
    let may = s
        .account
        .as_ref()
        .is_some_and(|account| account.may_use_chatgpt == Some(true));
    let content = match &s.plan.plan {
        Some(plan) => connected(t, plan, s.plan.is_connecting, ui),
        None if may => offer(t, &s.plan, ui),
        None => return None,
    };
    let problem = s.plan.problem.filter(|_| !s.plan.is_connecting);
    let problem =
        problem.map(|problem| alert(t, Alert::Error, problem_words(problem)).key("plan-problem"));
    let card = col()
        .key("plan")
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .radius(CARD_RADIUS)
        .fill(t.card);
    let (title, rest) = content;
    Some(card.child(title).children(problem).children(rest))
}

fn title(t: &Theme, words: &str) -> El {
    text(words.to_owned())
        .font(t.font(NAME))
        .color(t.text)
        .w_full()
        .wrap()
}

/// While the browser is open.
fn waiting(t: &Theme, ui: &Ui) -> [El; 2] {
    let give_up = |s: &mut State| s.send(crate::worker::Command::GiveUpPlan);
    [
        loading(t, &ui.kit, "Waiting for your browser…").key("plan-waits"),
        quiet_button(t, "plan-give-up", "Cancel", t.text_secondary).on_press(give_up),
    ]
}

fn offer(t: &Theme, view: &View, ui: &Ui) -> (El, Vec<El>) {
    let mut rest = vec![small(
        t,
        "Reads your photos and finds their places with your own plan instead of Pinhole's AI budget. \
         Costs nothing extra, and has the limits of your plan.",
    )];
    if view.is_connecting {
        rest.extend(waiting(t, ui));
    } else {
        rest.push(button(t, "plan-connect", CONNECT).on_press(ask(Ask::ConnectPlan(false))));
        if let Some(email) = &view.before {
            rest.push(small(t, format!("Connected before: {email}")));
            rest.push(another(t));
        }
    }
    (title(t, "Use your ChatGPT plan"), rest)
}

fn another(t: &Theme) -> El {
    quiet_button(
        t,
        "plan-another",
        "Use another ChatGPT account",
        t.text_secondary,
    )
    .on_press(ask(Ask::ConnectPlan(true)))
}

fn connected(t: &Theme, plan: &Plan, is_connecting: bool, ui: &Ui) -> (El, Vec<El>) {
    let usage = |s: &mut State, tx: &mut Tx| s.browse(USAGE_PAGE, tx);
    let again = |s: &mut State| s.send(crate::worker::Command::TryPlanAgain);
    let mut rest = vec![
        text(plan.email.clone())
            .font(t.font(BODY))
            .color(t.text_secondary)
            .w_full()
            .wrap_anywhere(),
    ];
    // A limit ends by itself, and OpenAI wants its page to be the first thing to look at then.
    let kind = match plan.stop {
        None | Some(Stop::Limit { .. }) => Alert::Warning,
        Some(_) => Alert::Error,
    };
    rest.extend(why(plan).map(|words| alert(t, kind, words).key("plan-stop")));
    let to_disconnect = ask(Ask::DisconnectPlan);
    let try_again = quiet_button(t, "plan-try-again", "Try again", t.action_text).on_press(again);
    let is_working = plan.stop.is_none();
    match plan.stop {
        Some(Stop::Ended) if is_connecting => rest.extend(waiting(t, ui)),
        Some(Stop::Ended) => {
            rest.push(button(t, "plan-connect", CONNECT).on_press(ask(Ask::ConnectPlan(false))));
            rest.push(another(t));
        }
        Some(Stop::Limit { .. }) => {
            rest.push(button(t, "plan-usage", "Manage usage").on_press(usage));
            rest.push(try_again);
        }
        Some(Stop::NotAllowed | Stop::Unsupported) => rest.push(try_again),
        None => rest.push(small(
            t,
            "Reads your photos and finds their places, also in the background. Pinhole, Codex and other \
             apps share its allowance.",
        )),
    }
    rest.push(if is_working {
        breaking(t, row())
            .w_full()
            .gap(8.0)
            .child(
                half(t, "plan-usage", "Manage usage")
                    .fill(t.control_track)
                    .on_press(usage),
            )
            .child(
                half(t, "plan-disconnect", "Disconnect")
                    .fill(t.control_track)
                    .on_press(to_disconnect),
            )
    } else {
        quiet_button(t, "plan-disconnect", "Disconnect", t.text_secondary).on_press(to_disconnect)
    });
    let words = if is_working {
        "Using your ChatGPT plan"
    } else {
        "Your ChatGPT plan"
    };
    (title(t, words), rest)
}

/// What takes the place of the AI budget while a plan is connected.
pub(super) fn budget_rests(t: &Theme) -> El {
    col()
        .key("budget-rests")
        .w_full()
        .padding(14.0)
        .gap(4.0)
        .radius(CARD_RADIUS)
        .fill(t.card)
        .child(title(t, "AI budget"))
        .child(soft(t, "Not used while ChatGPT is connected."))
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

pub(super) fn disconnect_question() -> Confirmation<'static> {
    Confirmation {
        title: "Disconnect ChatGPT?",
        words: "Pinhole's AI budget is used again, also for photos that wait now.".into(),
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
