//! Words the screens show.

use chrono::{NaiveDate, NaiveDateTime, Timelike};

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
}
