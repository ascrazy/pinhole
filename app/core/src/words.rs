//! What to tell the mapper when something did not work, by its code.

/// Why the background work failed.
pub fn explain(code: &str) -> &'static str {
    match code {
        "unavailable" => "The AI service did not answer.",
        "limit" => "The AI service has reached a limit.",
        "ai_limit" => {
            "The AI service has reached its spending limit. This goes on later, while the app is open."
        }
        "not_allowed" => "The AI service refused access, or the budget is used up.",
        "too_long" | "bad_answer" => "The AI gave an unusable answer.",
        "refused" => "The AI refused to read this photo.",
        "no_location" => "The photo has no location.",
        "photo_purged" => "The photo was deleted.",
        "photo_too_large" => "The photo has too many pixels to be read.",
        "photo_damaged" => "The photo is damaged.",
        "crashed" => "The app stopped again and again while it worked on this photo.",
        "osm_unavailable" => "The map data service did not answer.",
        _ => "Something went wrong.",
    }
}

/// The account is blocked, or has to look at the terms.
pub const BLOCKED: &str = "OpenStreetMap does not let you edit right now. Its website says why.";
pub const NOT_CONNECTED: &str = "Sign in with OpenStreetMap to send this.";
/// How [`other_account`] begins.
const PUBLISHED_AS: &str = "You published this ";

/// Why an edit waits while someone else than its author is signed in. It never goes out in another name.
pub fn other_account(name: Option<&str>) -> String {
    let who = name.map_or_else(
        || "with another account".into(),
        |name| format!("as {name}"),
    );
    format!("{PUBLISHED_AS}{who}. Sign in with that account to send it, or take it back.")
}

pub fn is_other_account(problem: &str) -> bool {
    problem.starts_with(PUBLISHED_AS)
}

/// Why a place that the mapper wanted to remove is still there.
pub fn why_not_removed(code: &str) -> &'static str {
    match code {
        "changed" => "Someone else has changed it, so look at it again.",
        "in_use" => {
            "Its pin is part of something larger, so it can only be removed on openstreetmap.org."
        }
        _ => "OpenStreetMap did not accept it.",
    }
}

/// A map draft can no longer be sent.
pub const PLACE_GONE: &str = "This place is no longer on OpenStreetMap. Your edits are still here.";

/// Why a place is not sent yet, or why it has to be checked again, and whether that is an error. See
/// `problem_is_error` of a ticket.
pub fn why_not_sent(code: &str) -> (&'static str, bool) {
    match code {
        "gone" => (PLACE_GONE, true),
        "changed" => ("The map changed, so check it again.", false),
        "in_use" => (
            "That pin is part of a building, so it can't be replaced.",
            true,
        ),
        "not_connected" => (NOT_CONNECTED, true),
        "returned" => (
            "Pinhole's server could not send this. Publish it again.",
            false,
        ),
        "sent_elsewhere" => (
            "Another phone of yours has published this photo already.",
            true,
        ),
        "unknown" => (
            "This may be on the map already. Look there before you publish it again.",
            false,
        ),
        "blocked" => (BLOCKED, true),
        "not_allowed" => ("OpenStreetMap refused your account. Sign in again.", true),
        "limit" => ("OpenStreetMap wants a break. The app goes on later.", false),
        "unavailable" => ("OpenStreetMap did not answer. The app keeps trying.", false),
        "uncertain" => (
            "The connection was lost. The app is finding out whether it arrived.",
            false,
        ),
        // The database did not work, which has nothing to do with this place.
        "internal" => ("Something went wrong. The app keeps trying.", false),
        _ => ("OpenStreetMap did not accept this.", true),
    }
}
