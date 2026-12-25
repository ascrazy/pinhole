//! Words the screens show.

use chrono::{NaiveDate, NaiveDateTime, Timelike};
use osm_companion_api::{Ticket, TicketState};

fn taken(local: Option<&str>) -> Option<NaiveDateTime> {
    local?.parse().ok()
}

/// "Thursday evening", unless the walk has a title.
pub fn walk_name(title: Option<&str>, first_captured_local: Option<&str>) -> String {
    if let Some(title) = title {
        return title.to_owned();
    }
    let Some(time) = taken(first_captured_local) else {
        return "New walk".into();
    };
    let part = match time.hour() {
        5..12 => "morning",
        12..18 => "afternoon",
        18..23 => "evening",
        _ => "night",
    };
    format!("{} {part}", time.format("%A"))
}

/// "24 Dec, 15 photos".
pub fn walk_details(first_captured_local: Option<&str>, photos: usize) -> String {
    let count = count(photos, "photo");
    match taken(first_captured_local) {
        Some(time) => format!("{}, {count}", time.format("%-d %b")),
        None => count,
    }
}

/// "24 Dec, 3 of 15 checked".
pub fn walk_checked(
    first_captured_local: Option<&str>,
    photos: usize,
    tickets: &[Ticket],
) -> String {
    use TicketState::{Ready, Sent, Skipped};
    let checked = tickets
        .iter()
        .filter(|t| matches!(t.state, Ready | Sent | Skipped))
        .count();
    let is_sent = checked > 0 && !tickets.iter().any(|ticket| ticket.state == Ready);
    let all = checked == photos;
    let words = match checked {
        _ if photos == 0 => "no photos yet".into(),
        _ if all && is_sent => format!("{} sent", count(photos, "photo")),
        _ if all => format!("{} checked", count(photos, "photo")),
        _ => format!("{checked} of {photos} checked"),
    };
    match taken(first_captured_local) {
        Some(time) => format!("{}, {words}", time.format("%-d %b")),
        None => words,
    }
}

/// "24 Dec" for "2026-12-24".
pub fn day(date: &str) -> String {
    date.parse::<NaiveDate>().map_or_else(
        |_| date.to_owned(),
        |date| date.format("%-d %b").to_string(),
    )
}

/// "1 photo", "2 photos".
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_are_named_by_day_and_time() {
        let name = |time| walk_name(None, Some(time));
        assert_eq!(name("2026-12-24T19:58:03"), "Thursday evening");
        assert_eq!(name("2026-12-20T05:00:00"), "Sunday morning");
        assert_eq!(name("2026-12-20T12:00:00"), "Sunday afternoon");
        assert_eq!(name("2026-12-20T23:10:00"), "Sunday night");
        assert_eq!(
            walk_name(Some("Old town"), Some("2026-12-20T12:00:00")),
            "Old town"
        );
        assert_eq!(walk_name(None, None), "New walk");
        assert_eq!(name("nonsense"), "New walk");
    }

    #[test]
    fn details_count_photos() {
        assert_eq!(
            walk_details(Some("2026-12-04T10:00:00"), 15),
            "4 Dec, 15 photos"
        );
        assert_eq!(walk_details(None, 1), "1 photo");
    }

    #[test]
    fn an_open_walk_counts_what_is_checked() {
        use crate::review::tests::ticket;
        let time = Some("2026-12-04T10:00:00");
        let walk = |states: &[TicketState]| -> Vec<_> {
            states.iter().map(|state| ticket("t", *state)).collect()
        };
        use TicketState::{NeedsReview, Ready, Sent, Skipped, Working};
        for (states, words) in [
            (&[NeedsReview, Working][..], "4 Dec, 0 of 3 checked"),
            (&[Ready, Skipped, NeedsReview], "4 Dec, 2 of 3 checked"),
            (&[Ready, Skipped, Sent], "4 Dec, 3 photos checked"),
            (&[Sent, Skipped, Sent], "4 Dec, 3 photos sent"),
        ] {
            assert_eq!(walk_checked(time, 3, &walk(states)), words);
        }
        assert_eq!(walk_checked(None, 0, &[]), "no photos yet");
    }
}
