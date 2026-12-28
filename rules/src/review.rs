//! What the mapper's answers and decisions do to a ticket.

use osm_companion_api::{
    Action, AnswerPlace, Change, Decision, Location, ObjectId, PlaceAnswer, Replaced, Tags, Ticket,
    TicketPlace, TicketState,
};
use serde::{Deserialize, Serialize};

use crate::{edit, hours};

/// The longest value OpenStreetMap accepts.
const LONGEST: usize = 255;

/// Why something cannot be decided like this, in words for the mapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wrong(pub &'static str);

/// Suggests changes to a place. What the mapper `decided` about suggestions that stay the same is
/// kept, which the second value says.
pub fn suggest(input: edit::Input, decided: &[Change]) -> Vec<(Change, bool)> {
    let changes = edit::changes(input).into_iter().map(|change| {
        let mut change = Change {
            key: change.key,
            action: change.action,
            old: change.old,
            value: change.new.clone(),
            suggested: change.new,
            decision: change.decision,
            source: change.source.as_str().into(),
            fact_id: change.fact_id,
            optional: change.optional,
            issues: change.issues.into_iter().map(str::to_owned).collect(),
            old_hours: None,
            new_hours: None,
        };
        let is_too_long = |value: &String| value.chars().count() > LONGEST;
        if change.value.as_ref().is_some_and(is_too_long) {
            change.value = None;
            change.decision = Decision::Pending;
            change.issues.push("too_long".into());
        }
        let before = decided.iter().find(|before| {
            (&before.key, before.action, &before.old, &before.suggested)
                == (&change.key, change.action, &change.old, &change.suggested)
        });
        if let Some(before) = before {
            change.decision = before.decision;
            change.value.clone_from(&before.value);
        }
        (change, before.is_some())
    });
    changes.collect()
}

/// What the mapper chose from the list is no question any more.
pub fn accept_kind(changes: &mut [Change], kind: &str) {
    for change in changes {
        if change.says_kind(Some(kind)) {
            change.decision = Decision::Accepted;
        }
    }
}

/// The mapper accepts, changes or rejects one suggestion. `place` says which place it is.
pub fn decide(
    changes: &mut [Change],
    place: Option<PlaceAnswer>,
    key: &str,
    decision: Decision,
    value: Option<&str>,
) -> Result<(), Wrong> {
    let found = changes.iter_mut().find(|change| change.key == key);
    let change = found.ok_or(Wrong("there is no such change"))?;
    let value = value.map(str::trim).filter(|value| !value.is_empty());
    let value = match (change.action, decision) {
        (Action::Remove, _) => None,
        // Starting over also takes back what the mapper wrote.
        (Action::Set, Decision::Pending) => value
            .map(str::to_owned)
            .or_else(|| change.suggested.clone()),
        (Action::Set, _) => value.map(str::to_owned).or_else(|| change.value.clone()),
    };
    let mut to = decision;
    if change.action == Action::Set && decision == Decision::Accepted {
        let value = value.as_ref().ok_or(Wrong("write a value first"))?;
        check(key, value)?;
        if Some(value) == change.old.as_ref() {
            // What the map already says is no change.
            to = Decision::Rejected;
        }
    }
    let before = change.decision;
    change.decision = to;
    change.value = value;
    if let Some(place) = place.filter(|_| key == "name") {
        for follower in changes.iter_mut().filter(|it| it.follows_name(place)) {
            let after = follower.after_name(before, to);
            follower.decision = after.unwrap_or(follower.decision);
        }
    }
    Ok(())
}

/// Whether OpenStreetMap would take this value.
pub fn check(key: &str, value: &str) -> Result<(), Wrong> {
    if value.chars().count() > LONGEST {
        return Err(Wrong("OpenStreetMap accepts at most 255 characters"));
    }
    if value.chars().any(char::is_control) {
        return Err(Wrong("the value must be a single line"));
    }
    if key == "opening_hours" && !hours::is_valid(value) {
        return Err(Wrong(
            "these are not valid opening hours, such as Mo-Fr 09:00-17:00",
        ));
    }
    Ok(())
}

/// Adds the hours as on a sign, for showing them.
pub fn read_hours(change: &mut Change) {
    if change.key == "opening_hours" {
        change.old_hours = change.old.as_deref().and_then(hours::as_on_sign);
        change.new_hours = change.value.as_deref().and_then(hours::as_on_sign);
    }
}

/// What the phone knows about a place on the map that the mapper chose, or that a new one replaces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub location: Option<Location>,
    pub tags: Tags,
}

/// The ticket as it will be after an answer about the place, as far as this can be known without the
/// server. None if it cannot.
pub fn answered(ticket: &Ticket, answer: &AnswerPlace, known: Option<&Known>) -> Option<Ticket> {
    let is_same = answer.answer == PlaceAnswer::Same;
    let place = ticket.place.as_ref();
    let suggestion = ticket.suggestion.as_ref();
    let kind = answer
        .kind
        .clone()
        // What the mapper chose before stays, for example when a new place is moved.
        .or_else(|| place?.kind.clone())
        .or_else(|| suggestion?.kind.clone());
    let replaces = match answer.replaces.filter(|_| !is_same) {
        Some(object) => Some(Replaced {
            object,
            tags: known?.tags.clone(),
        }),
        None => None,
    };
    let none = Tags::new();
    let tags = if is_same { &known?.tags } else { &none };
    let location = answer
        .location
        .filter(|_| !is_same)
        .or_else(|| known?.location);
    let object: Option<ObjectId> = answer.object.filter(|_| is_same);
    // It needs one or the other.
    if is_same && object.is_none() || !is_same && location.is_none() {
        return None;
    }
    let days = ticket.photos.iter();
    let day = days
        .filter_map(|photo| photo.captured_local.as_deref())
        .min();
    let input = edit::Input {
        answer: answer.answer,
        tags,
        facts: &ticket.facts,
        kind: kind.as_deref(),
        day: day.and_then(|time| time.get(..10)?.parse().ok()),
    };
    // What waits was not decided by the mapper. For all else, it makes no difference who did.
    let decided = ticket.changes.iter();
    let decided = decided.filter(|change| change.decision != Decision::Pending);
    let decided: Vec<_> = decided.cloned().collect();
    let changes = suggest(input, &decided).into_iter();
    let mut changes: Vec<_> = changes.map(|(change, _)| change).collect();
    if let Some(kind) = &answer.kind {
        accept_kind(&mut changes, kind);
    }
    changes.iter_mut().for_each(read_hours);
    let hours = tags.get("opening_hours");
    Some(Ticket {
        state: TicketState::NeedsReview,
        place: Some(TicketPlace {
            answer: answer.answer,
            by_app: false,
            object,
            location,
            hours: hours.and_then(|tag| hours::as_on_sign(tag)),
            tags: tags.clone(),
            kind,
            replaces,
        }),
        changes,
        ..ticket.clone()
    })
}

/// Whether a ticket shows the result of this answer already.
pub fn is_answered(ticket: &Ticket, answer: &AnswerPlace) -> bool {
    ticket.place.as_ref().is_some_and(|place| {
        place.answer == answer.answer
            && place.object == answer.object
            && place.replaces.as_ref().map(|old| old.object) == answer.replaces
            && (answer.kind.is_none() || place.kind == answer.kind)
            && (answer.location.is_none() || is_near(place.location, answer.location))
    })
}

/// The same point, apart from what is lost when a number is written down and read again.
pub fn is_near(a: Option<Location>, b: Option<Location>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a.lat - b.lat).abs() < 1e-7 && (a.lon - b.lon).abs() < 1e-7,
        (None, None) => true,
        _ => false,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn change(key: &str, old: Option<&str>, value: &str) -> Change {
        Change {
            key: key.into(),
            action: Action::Set,
            old: old.map(str::to_owned),
            suggested: Some(value.into()),
            value: Some(value.into()),
            decision: Decision::Pending,
            source: "fact".into(),
            fact_id: None,
            optional: false,
            issues: vec![],
            old_hours: None,
            new_hours: None,
        }
    }

    #[test]
    fn a_decision_changes_what_follows_from_it_and_nothing_if_it_is_wrong() {
        let phone = Change {
            action: Action::Remove,
            suggested: None,
            value: None,
            source: "place_answer".into(),
            ..change("phone", Some("1"), "")
        };
        let hours = change("opening_hours", Some("Mo 09:00-17:00"), "Mo 10:00-17:00");
        let mut all = vec![change("name", Some("Tao"), "Thaim"), phone, hours];
        let start = all.clone();
        let mut to = |key, decision, value| {
            let same = Some(PlaceAnswer::Same);
            let result = decide(&mut all, same, key, decision, value);
            (result, all.clone())
        };
        use Decision::{Accepted, Pending, Rejected};
        for (key, value) in [("opening_hours", "at noon"), ("name", "a\nb"), ("x", "y")] {
            let (result, after) = to(key, Accepted, Some(value));
            assert!(result.is_err() && after == start, "{key}");
        }
        let of = |all: &[Change]| [0, 1, 2].map(|n| all[n].decision);
        assert_eq!(
            of(&to("name", Rejected, None).1),
            [Rejected, Rejected, Pending]
        );
        assert_eq!(
            of(&to("name", Accepted, None).1),
            [Accepted, Pending, Pending]
        );
        // What the map says already is no change.
        let (_, all) = to("name", Accepted, Some(" Tao "));
        assert_eq!((all[0].decision, all[1].decision), (Rejected, Rejected));
        let (_, all) = to("name", Pending, None);
        assert_eq!(all[0].value.as_deref(), Some("Thaim"));
    }
}
