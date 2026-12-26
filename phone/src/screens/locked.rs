//! What is shown instead of the app when the server needs a newer version of it.

use pinhole_design::{BODY, HEADING, button, icons::LOGO};
use rune::{Align, El, Tx, col, icon, text};

use super::messages;
use crate::{
    app::{State, Ui},
    server::download_page,
};

pub fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let words =
        "This version is too old for the server. Your photos stay on this phone until then.";
    col()
        .key("locked")
        .w_full()
        .h_full()
        .px(16.0)
        .pt(ui.top + 16.0)
        .fill(t.bg)
        .child(
            col()
                .key("locked-page")
                .w_full()
                .grow(1.0)
                .gap(14.0)
                .center()
                .child(icon(&LOGO, 104.0))
                .child(text("Please update Pinhole").font(HEADING).color(t.text))
                .child(
                    text(words)
                        .font(BODY)
                        .color(t.text_secondary)
                        .align(Align::Center)
                        .max_w(310.0)
                        .wrap(),
                ),
        )
        .child(
            button(t, "get-update", "Get the update")
                .on_press(|s: &mut State, tx: &mut Tx| s.browse(&download_page(), tx)),
        )
        .child(
            col()
                .pin(Some(16.0), Some(ui.top + 16.0), Some(16.0), None)
                .child(messages(s, ui, "locked", false)),
        )
}
