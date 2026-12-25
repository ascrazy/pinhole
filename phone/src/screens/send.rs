//! The last look at a walk before it goes to OpenStreetMap, and what became of it.

use osm_companion_api::{Sent, Ticket, TicketState};
use rune::{El, ScrollSpec, Tx, col, row, text, tok::Theme};
use rune_kit::Spinner;

use super::{
    BODY, HEADING, NAME, SMALL, back, button, heading, messages, quiet_button, soft, writing,
};
use crate::{
    app::{Sending, State, Ui},
    labels::count,
    review::{summary, title},
};

pub fn screen(s: &State, ui: &Ui, id: &str) -> El {
    let t = &ui.theme;
    let page = col()
        .w_full()
        .h_full()
        .gap(10.0)
        .child(back(t, "send", "Walk"))
        .child(col().w_full().px(16.0).child(messages(s, ui, "send", true)));
    let (content, footer) = match &s.sending {
        Sending::Done(sent) => (result(t, sent), done(t, sent)),
        _ => (preview(s, ui, id), confirm(s, ui, id)),
    };
    let page = page.child(
        col()
            .key(format!("send-{id}"))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(content),
    );
    if ui.keyboard > 0.0 {
        return page;
    }
    page.child(footer)
}

fn ready<'a>(s: &'a State, id: &str) -> impl Iterator<Item = &'a Ticket> + use<'a> {
    let tickets = s.tickets(id).iter();
    tickets.filter(|ticket| ticket.state == TicketState::Ready)
}

fn preview(s: &State, ui: &Ui, id: &str) -> El {
    let t = &ui.theme;
    let mut list = col()
        .w_full()
        .px(16.0)
        .pb(24.0)
        .gap(8.0)
        .child(text("Send to OpenStreetMap").font(HEADING).color(t.text))
        .child(soft(
            t,
            "This changes the public map in your name. Your photos stay private.",
        ))
        .child(heading(t, "Comment for other mappers"))
        .child(writing(
            t,
            "comment",
            "What you did",
            &s.comment,
            |s| &mut s.comment,
            |input| input,
        ))
        .child(heading(t, &count(ready(s, id).count(), "place")));
    for ticket in ready(s, id) {
        let mut card = col()
            .w_full()
            .padding(12.0)
            .gap(2.0)
            .radius(12.0)
            .fill(t.card)
            .child(text(title(ticket)).font(NAME).color(t.text).w_full().wrap());
        for line in summary(ticket) {
            card = card.child(
                text(line)
                    .font(SMALL)
                    .color(t.text_secondary)
                    .w_full()
                    .wrap(),
            );
        }
        list = list.child(card);
    }
    list
}

fn confirm(s: &State, ui: &Ui, id: &str) -> El {
    let t = &ui.theme;
    let area = col().w_full().px(16.0).pb(16.0).gap(8.0);
    if !s.details.get(id).is_some_and(|detail| detail.can_send) {
        return area.child(soft(
            t,
            "Your OpenStreetMap account is not connected yet. Everything stays ready until then.",
        ));
    }
    if s.sending == Sending::OnTheWay {
        let spinner = Spinner::new().size(18.0).color(t.text_secondary);
        return area.child(
            row()
                .w_full()
                .h(52.0)
                .gap(10.0)
                .center()
                .child(spinner.build(&ui.kit))
                .child(text("Sending…").font(BODY).color(t.text_secondary)),
        );
    }
    let area = match &s.sending {
        Sending::Failed(why) => area.child(soft(t, format!("Not finished: {why}."))),
        _ => area,
    };
    let id = id.to_owned();
    area.child(button(t, "confirm-send", "Send").on_press(move |s: &mut State| s.send_walk(&id)))
}

fn result(t: &Theme, sent: &Sent) -> El {
    let mut lines = col().w_full().px(16.0).gap(8.0);
    if sent.sent > 0 {
        let words = format!("{} sent", count(sent.sent, "place"));
        lines = lines
            .child(text(words).font(HEADING).color(t.text))
            .child(soft(t, "Thank you! The map shows it within a few minutes."));
    }
    if sent.check_again > 0 {
        let what = count(sent.check_again, "photo");
        lines = lines
            .child(
                text(format!("{what} to check again"))
                    .font(NAME)
                    .color(t.text),
            )
            .child(soft(
                t,
                "Someone changed the same details on the map in the meantime.",
            ));
    }
    lines
}

fn done(t: &Theme, sent: &Sent) -> El {
    let mut area = col().w_full().px(16.0).pb(16.0).child(
        button(t, "back-to-walk", "Back to the walk")
            .on_press(|s: &mut State, tx: &mut Tx| s.back(tx)),
    );
    if let Some(url) = sent.changeset_url.clone() {
        area = area.child(
            quiet_button(t, "open-changeset", "Look at it on openstreetmap.org").on_press(
                move |s: &mut State, tx: &mut Tx| {
                    if tx.open_url(&url).is_err() {
                        s.notice = Some(format!("No browser could open {url}"));
                    }
                },
            ),
        );
    }
    area
}
