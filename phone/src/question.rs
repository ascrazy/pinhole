//! What ChatGPT gets to know when the mapper is not sure how to map something.

use pinhole_api::{Action, Change, Decision, Location, ObjectId, Place, PlaceAnswer, Tags, Ticket};

use crate::{
    facts::{self, Row},
    review::one_line,
};

/// How many of the likely places are listed.
const PLACES: usize = 5;

/// What the mapper is doing at the moment.
#[derive(Debug, Default)]
pub struct Now<'a> {
    /// The title of the open step.
    pub step: Option<String>,
    /// The place that is marked on the map, but not chosen yet.
    pub marked: Option<&'a Place>,
    /// The tags that are being written.
    pub writing: Vec<(&'a str, &'a str)>,
}

/// Everything about a ticket. It ends where the mapper writes the question.
pub fn about(ticket: &Ticket, now: &Now, with_photo: bool) -> String {
    let mut all = String::from(
        "I'm checking a place for OpenStreetMap and I'm not sure how to map it. Help me with the \
         right tags, following the OpenStreetMap wiki and what mappers commonly use. Say so if you \
         are not sure either.",
    );
    if with_photo {
        all +=
            " The photo is attached. Trust it more than the text below, which an app read from it.";
    }
    all += "\n";

    let taken = ticket.photos.first();
    if let Some(time) = taken.and_then(|photo| photo.captured_local.as_deref()) {
        all += &format!("\nPhoto taken: {}", time.replace('T', " "));
    }
    if let Some(at) = ticket.location {
        all += &format!("\nPhoto location, roughly: {}", position(at));
    }
    all += "\n";

    let rows = facts::rows(&ticket.facts);
    section(&mut all, "On the sign", rows.about.iter().map(fact));
    section(
        &mut all,
        "Also on the photo, but temporary or about someone else",
        rows.unused.iter().map(fact),
    );
    place(&mut all, ticket);
    let changes = ticket.changes.iter();
    let changes = changes.filter(|change| change.source != "check_date");
    section(&mut all, "Changes the app suggests", changes.map(change));

    let marked = now.marked.map(|place| {
        let place = candidate(place);
        format!("Marked on the map, but not chosen yet: {place}")
    });
    let step = now.step.as_ref().map(|step| format!("Open step: {step}"));
    let writing = now.writing.iter();
    let writing = writing.map(|(key, value)| format!("I'm writing: {key}={value}"));
    let doing = step.into_iter().chain(marked).chain(writing);
    section(&mut all, "What I'm doing right now", doing);

    all += "\nMy question: ";
    all
}

fn section(all: &mut String, title: &str, lines: impl Iterator<Item = String>) {
    let mut lines = lines.peekable();
    if lines.peek().is_none() {
        return;
    }
    *all += &format!("\n{title}:\n");
    for line in lines {
        *all += &format!("- {line}\n");
    }
}

fn position(at: Location) -> String {
    format!("{:.6}, {:.6}", at.lat, at.lon)
}

fn link(object: ObjectId) -> String {
    format!("https://www.openstreetmap.org/{object}")
}

fn fact(row: &Row) -> String {
    let unsure = if row.certain { "" } else { " (hard to read)" };
    format!("{}: {}{unsure}", row.label, one_line(&row.value))
}

fn tags(tags: &Tags) -> impl Iterator<Item = String> {
    tags.iter().map(|(key, value)| format!("{key}={value}"))
}

/// Which place it is, or which ones it might be.
fn place(all: &mut String, ticket: &Ticket) {
    let Some(place) = &ticket.place else {
        let suggestion = ticket.suggestion.as_ref();
        let places = suggestion.map_or(&[][..], |suggestion| &suggestion.places);
        let title = "I haven't chosen the place yet. On the map nearby";
        section(all, title, places.iter().take(PLACES).map(candidate));
        return;
    };
    match place.object {
        Some(object) => {
            let title = format!("On the map now, {}", link(object));
            section(all, &title, tags(&place.tags));
        }
        None if place.answer == PlaceAnswer::New => {
            *all += "\nThe place is not on the map yet, so it would be new.\n";
        }
        None => {}
    }
    if let Some(at) = place.location {
        *all += &format!("\nPosition on the map: {}\n", position(at));
    }
    if let Some(old) = &place.replaces {
        let title = format!("It replaces {}, which is deleted", link(old.object));
        section(all, &title, tags(&old.tags));
    }
}

fn candidate(place: &Place) -> String {
    let tags: Vec<_> = tags(&place.tags).collect();
    let far = place.distance_m;
    let link = link(place.object);
    format!("{link}, {far:.0} m from the photo: {}", tags.join("; "))
}

fn change(change: &Change) -> String {
    let key = &change.key;
    let what = match (change.action, &change.old, &change.value) {
        (Action::Remove, Some(old), _) => format!("remove {key}={old}"),
        (Action::Remove, None, _) => format!("remove {key}"),
        (Action::Set, Some(old), Some(new)) => format!("{key}={new}, instead of {old}"),
        (Action::Set, None, Some(new)) => format!("{key}={new}"),
        (Action::Set, _, None) => format!("{key}, still without a value"),
    };
    let decision = match change.decision {
        Decision::Accepted => "I accepted this",
        Decision::Rejected => "I rejected this",
        Decision::Pending if change.optional => "optional",
        Decision::Pending => "not decided yet",
    };
    format!("{what} ({decision})")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use pinhole_api::{Owner, Photo, Suggestion, TicketState};

    use super::*;
    use crate::review::tests as sample;

    #[test]
    fn it_has_the_sign_the_map_and_what_was_decided() {
        let changes = vec![
            Change {
                old: Some("Thaim Massage".into()),
                ..sample::change("name", Some("THAIM"), Decision::Pending)
            },
            sample::change("phone", Some("+48 22 1"), Decision::Accepted),
            sample::change("website", None, Decision::Rejected),
            Change {
                source: "check_date".into(),
                ..sample::change("check_date", Some("2026-12-24"), Decision::Accepted)
            },
        ];
        let mut ticket = sample::answered("t", PlaceAnswer::Same, changes);
        ticket.photos = vec![Photo {
            id: "p".into(),
            sha256: "a".into(),
            width: 3,
            height: 4,
            captured_local: Some("2026-12-24T19:58:03".into()),
            captured_offset: None,
            read_by: None,
            on_server: true,
        }];
        ticket.facts.push(pinhole_api::Fact {
            owner: Owner::SomeoneElse,
            certain: false,
            ..sample::fact("p", "phone", "+48 800 1")
        });
        let now = Now {
            step: Some("Name".into()),
            writing: vec![("name", "Thaim")],
            ..Now::default()
        };
        let all = about(&ticket, &now, true);
        let (_, facts) = all.split_once("\n\n").unwrap();
        assert_eq!(
            facts,
            "Photo taken: 2026-12-24 19:58:03\n\
             Photo location, roughly: 52.000000, 21.000000\n\
             \n\
             On the sign:\n\
             - name: THAIM\n\
             \n\
             Also on the photo, but temporary or about someone else:\n\
             - phone: +48 800 1 (hard to read)\n\
             \n\
             On the map now, https://www.openstreetmap.org/node/1:\n\
             - name=Thaim Massage\n\
             \n\
             Changes the app suggests:\n\
             - name=THAIM, instead of Thaim Massage (not decided yet)\n\
             - phone=+48 22 1 (I accepted this)\n\
             - remove website=old (I rejected this)\n\
             \n\
             What I'm doing right now:\n\
             - Open step: Name\n\
             - I'm writing: name=Thaim\n\
             \n\
             My question: "
        );
        assert!(all.contains("photo is attached"));
        assert!(!about(&ticket, &now, false).contains("attached"));
    }

    #[test]
    fn it_lists_places_that_fit_until_one_is_chosen() {
        let mut ticket = sample::ticket("t", TicketState::NeedsChoice);
        ticket.suggestion = Some(Suggestion {
            no_budget: false,
            answer: None,
            kind: None,
            places: (1..9).map(|id| sample::place(id, "Tea", 0.1)).collect(),
        });
        let other = sample::place(20, "Other", 0.0);
        let now = Now {
            marked: Some(&other),
            ..Now::default()
        };
        let all = about(&ticket, &now, true);
        assert_eq!(all.matches("name=Tea; shop=tea").count(), PLACES);
        assert!(all.contains("not chosen yet: https://www.openstreetmap.org/node/20, 10 m"));
        ticket.place = sample::answered("t", PlaceAnswer::New, vec![]).place;
        let all = about(&ticket, &Now::default(), true);
        assert!(all.contains("it would be new") && !all.contains("name=Tea"));
    }
}
