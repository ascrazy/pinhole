//! Words the screens show.

use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveDateTime, TimeDelta};

use crate::worker::LeftOut;

/// The day on which a photo was taken, where it was taken.
pub fn day_of(captured_local: &str) -> Option<NaiveDate> {
    let time: NaiveDateTime = captured_local.parse().ok()?;
    Some(time.date())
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
pub fn left_out(LeftOut { photos, blank }: LeftOut) -> (String, String) {
    let (have, was) = if photos == 1 {
        ("has", "this one was")
    } else {
        ("have", "these were")
    };
    let help = if blank > 0 {
        "Android hides it unless you include it in the photo picker. If the picker doesn't offer \
         that, update Android."
    } else {
        "Check that your camera app saves it."
    };
    let photos = count(photos, "photo");
    (
        format!("{photos} {have} no location"),
        format!("Pinhole looks for a place where its photo was taken, so {was} left out. {help}"),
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
            (
                "1 photo has no location".into(),
                "Pinhole looks for a place where its photo was taken, so this one was left out. \
                 Check that your camera app saves it."
                    .into()
            )
        );
        let (title, hidden) = words(3, 2);
        assert_eq!(title, "3 photos have no location");
        assert!(hidden.contains("so these were left out. Android"));
        assert!(hidden.contains("photo picker"), "{hidden}");
    }
}
