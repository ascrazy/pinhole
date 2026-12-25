//! What is shown instead of the app while the server does not let it in.

use rune::{Align, El, TextStyle, Tx, col, icon, text};
use rune_kit::Spinner;

use super::{BODY, HEADING, SMALL, button, messages, red, walks::LOGO};
use crate::{
    access::Lock,
    app::{APP_NAME, State, Ui},
};

pub fn screen(s: &State, ui: &Ui, lock: &Lock) -> El {
    let t = &ui.theme;
    let centered = |words: &str, font: TextStyle| {
        text(words.to_owned())
            .font(font)
            .color(t.text_secondary)
            .align(Align::Center)
            .max_w(310.0)
            .wrap()
    };
    let (title, words, problem, action) = match lock {
        Lock::Token(problem) => (
            APP_NAME,
            "The server needs an access token. Copy it on this phone, then paste it here. You only have to do this once.",
            problem.as_deref(),
            button(t, "paste-token", "Paste token")
                .on_press(|_: &mut State, tx: &mut Tx| tx.read_clipboard(State::use_copied)),
        ),
        Lock::Update => (
            "Please update Pinhole",
            "This version is too old for the server. Your photos stay on this phone until then.",
            None,
            button(t, "get-update", "Get the update")
                .on_press(|s: &mut State, tx: &mut Tx| s.get_update(tx)),
        ),
    };
    // As high as the button, so that nothing moves.
    let action = if s.is_checking_token {
        col()
            .key("checking-token")
            .label("Checking the token")
            .w_full()
            .h(52.0)
            .center()
            .child(Spinner::new().size(24.0).color(t.text).build(&ui.kit))
    } else {
        action
    };
    // Not next to the button, where Android says that something was pasted. It always takes its
    // space, so that nothing moves.
    let problem = centered(problem.unwrap_or_default(), SMALL)
        .key("token-problem")
        .min_h(36.0)
        .color(red());
    col()
        .key("locked")
        .w_full()
        .h_full()
        .px(16.0)
        .pt(ui.top + 16.0)
        .fill(t.bg)
        .child(messages(s, ui, "locked", false))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .gap(14.0)
                .center()
                .child(icon(&LOGO, 104.0))
                .child(text(title).font(HEADING).color(t.text))
                .child(centered(words, BODY))
                .child(problem),
        )
        .child(action)
}
