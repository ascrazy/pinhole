//! Words the screens show.

use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveDateTime, TimeDelta, Timelike};

use crate::worker::LeftOut;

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

/// What the clock of this phone showed at a time from the server.
pub fn clock(at: &str) -> Option<NaiveDateTime> {
    let time = DateTime::parse_from_rfc3339(at).ok()?;
    let offset = rune::LocalTime::at(time.timestamp_millis()).offset;
    time.naive_utc()
        .checked_add_signed(TimeDelta::seconds(offset.into()))
}

/// "Today", "Thursday, 24 December" or "24 December 2025".
pub fn day_name(day: NaiveDate, today: NaiveDate) -> String {
    if day == today {
        "Today".into()
    } else if day.checked_add_days(Days::new(1)) == Some(today) {
        "Yesterday".into()
    } else if day.year() == today.year() {
        day.format("%A, %-d %B").to_string()
    } else {
        day.format("%-d %B %Y").to_string()
    }
}

/// How many photos have no location, and what helps. The app only sees that it is missing, or that there
/// are zeros instead, so it cannot be sure why.
pub fn left_out(LeftOut { photos, blank }: LeftOut) -> String {
    let (have, were) = if photos == 1 {
        ("has", "it was")
    } else {
        ("have", "they were")
    };
    let help = if blank > 0 {
        "Android hides it unless you include it in the photo picker. If the picker doesn't offer \
         that, update Android."
    } else {
        "Check that your camera app saves it."
    };
    let photos = count(photos, "photo");
    format!("{photos} {have} no location, so {were} left out. {help}")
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
    fn days_are_named_as_seen_from_today() {
        let date = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap_or_default();
        let today = date(2026, 1, 2);
        assert_eq!(day_name(today, today), "Today");
        assert_eq!(day_name(date(2026, 1, 1), today), "Yesterday");
        assert_eq!(day_name(date(2025, 12, 31), today), "31 December 2025");
        assert_eq!(
            day_name(date(2026, 1, 1), date(2026, 3, 1)),
            "Thursday, 1 January"
        );
    }

    #[test]
    fn what_helps_depends_on_what_is_there_instead_of_a_location() {
        let words = |photos, blank| left_out(LeftOut { photos, blank });
        assert_eq!(
            words(1, 0),
            "1 photo has no location, so it was left out. Check that your camera app saves it."
        );
        let hidden = words(3, 2);
        assert!(hidden.starts_with("3 photos have no location, so they were left out. Android"));
        assert!(hidden.contains("photo picker"), "{hidden}");
    }

    #[test]
    fn details_count_photos() {
        assert_eq!(
            walk_details(Some("2026-12-04T10:00:00"), 15),
            "4 Dec, 15 photos"
        );
        assert_eq!(walk_details(None, 1), "1 photo");
    }
}
