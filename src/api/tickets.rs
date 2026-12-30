//! One ticket: its place, its changes and what the mapper decides.

use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{FromRequestParts, State},
    http::{StatusCode, request::Parts},
    routing::{delete, get, post},
};
use pinhole_ai::find;
use pinhole_api::{self as json, COMMAND_HEADER, REVISION_HEADER};
use serde::Deserialize;
use tower_http::compression::CompressionLayer;
use uuid::Uuid;

use super::{
    Shared,
    auth::OwnTicket,
    error::{Body, Params, Problem},
};
use crate::{
    app,
    gateway::AI_LIMIT,
    places::{Element, Point},
    review,
    rules::hours::{self, Comparison},
    store::{
        Tx, edits, jobs, photos, places, readings, sending,
        tickets::{self, Ticket},
        users,
    },
    surroundings::REACH,
};

pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route("/tickets/{id}", delete(remove).get(show))
        .route("/tickets/{id}/retry", post(retry))
        .route(
            "/tickets/{id}/places",
            // The walls of houses are long lists of numbers, which get about five times smaller.
            get(places_near).layer(CompressionLayer::new()),
        )
        .route("/tickets/{id}/place", post(answer_place))
        .route("/tickets/{id}/decision", post(decide))
        .route("/tickets/{id}/done", post(done))
        .route("/tickets/{id}/skip", post(skip))
        .route("/tickets/{id}/reopen", post(reopen))
}

fn location((lat, lon): Point) -> json::Location {
    json::Location { lat, lon }
}

/// Collects rows by ticket.
fn grouped<T>(rows: Vec<(String, T)>) -> HashMap<String, Vec<T>> {
    let mut all = HashMap::<_, Vec<_>>::new();
    for (ticket_id, row) in rows {
        all.entry(ticket_id).or_default().push(row);
    }
    all
}

/// Whether a place has the hours on the sign.
fn same_hours(facts: &[json::Fact], tags: &json::Tags) -> Option<bool> {
    let is_ours = |fact: &&json::Fact| fact.owner == json::Owner::Business && !fact.temporary;
    let sign = facts
        .iter()
        .filter(is_ours)
        .find(|fact| fact.hours.is_some())?;
    match hours::compare_fact(sign, Some(tags.get("opening_hours")?))? {
        Comparison::Same => Some(true),
        Comparison::Different(_) => Some(false),
        Comparison::Unclear(_) => None,
    }
}

fn compare_hours(place: &mut json::Place, facts: &[json::Fact]) {
    place.same_hours = same_hours(facts, &place.tags);
    let tag = place.tags.get("opening_hours");
    place.hours = tag.and_then(|tag| hours::as_on_sign(tag));
}

/// Every ticket of a walk, in the order the photos were taken.
pub(crate) async fn of_walk(
    context: &Shared,
    tx: &mut Tx,
    walk_id: &str,
) -> sqlx::Result<Vec<json::Ticket>> {
    let photos = photos::of_walk(tx, walk_id).await?;
    let mut photos = grouped(
        photos
            .into_iter()
            .map(|photo| {
                let view = json::Photo {
                    id: photo.id,
                    sha256: photo.sha256,
                    width: photo.width,
                    height: photo.height,
                    captured_local: photo.captured_local,
                    captured_offset: photo.captured_offset,
                    read_by: photo.read_by,
                    on_server: photo.on_server,
                };
                (photo.ticket_id, view)
            })
            .collect(),
    );
    let mut progress: HashMap<_, _> = jobs::progress_of_walk(tx, walk_id)
        .await?
        .into_iter()
        .map(|progress| (progress.ticket_id.clone(), progress))
        .collect();
    let mut facts = grouped(readings::facts_of_walk(tx, walk_id).await?);
    let mut changes = grouped(edits::changes_of_walk(tx, walk_id).await?);
    let suggestions = places::suggestions_of_walk(tx, walk_id).await?;
    let mut suggestions: HashMap<_, _> = suggestions.into_iter().collect();
    let snapshots = places::snapshots_of_walk(tx, walk_id).await?;
    let mut snapshots: HashMap<_, _> = snapshots.into_iter().collect();
    let replaced = places::replaced_of_walk(tx, walk_id).await?;
    let mut replaced: HashMap<_, _> = replaced.into_iter().collect();
    let sent = sending::objects_of_walk(tx, walk_id).await?;
    let sent: HashMap<_, _> = sent.into_iter().collect();
    let is_connected = users::owner_can_send(tx, walk_id).await?;
    let waits_for_money = jobs::waits_for_money(tx, walk_id, app::now()).await?;
    for change in changes.values_mut().flatten() {
        if change.key == "opening_hours" {
            change.old_hours = change.old.as_deref().and_then(hours::as_on_sign);
            change.new_hours = change.value.as_deref().and_then(hours::as_on_sign);
        }
    }
    for (ticket_id, suggestion) in &mut suggestions {
        let facts = facts.get(ticket_id).map_or(&[][..], Vec::as_slice);
        // Otherwise, the AI is asked whenever a sign says something.
        suggestion.no_budget = suggestion.answer.is_none() && !find::sign(facts).is_empty();
        for place in &mut suggestion.places {
            compare_hours(place, facts);
        }
    }
    let view = |ticket: Ticket| {
        let progress = progress.remove(&ticket.id);
        let snapshot = snapshots.remove(&ticket.id);
        let stuck = progress.as_ref().is_some_and(jobs::Progress::stuck);
        let problem = match (ticket.state, &ticket.send_problem) {
            (json::TicketState::Ready, _) if !is_connected => Some((NOT_CONNECTED, true)),
            (_, Some(code)) => Some(why_not_sent(code)),
            (json::TicketState::Working, None) => progress
                .as_ref()
                .and_then(|progress| {
                    let waits =
                        waits_for_money && progress.reading() == json::ReadingState::Waiting;
                    let own = progress.error_code.as_deref();
                    own.or(waits.then_some(AI_LIMIT))
                        .filter(|code| *code != json::OWN_AI_WAITS)
                })
                .map(|code| (explain(code), stuck)),
            _ => None,
        };
        json::Ticket {
            photos: photos.remove(&ticket.id).unwrap_or_default(),
            location: ticket.location.map(location),
            reading: progress
                .as_ref()
                .map_or(json::ReadingState::Waiting, jobs::Progress::reading),
            stuck,
            problem: problem.map(|(words, _)| words.to_owned()),
            problem_is_error: problem.is_some_and(|(_, is_error)| is_error),
            map_url: sent
                .get(&ticket.id)
                .and_then(|object| context.page(*object)),
            facts: facts.remove(&ticket.id).unwrap_or_default(),
            suggestion: suggestions.remove(&ticket.id),
            place: ticket.place.map(|place| json::TicketPlace {
                answer: place.answer,
                by_app: place.by_app,
                object: place.object,
                location: place
                    .new_location
                    .or_else(|| snapshot.as_ref()?.location)
                    .map(location),
                hours: snapshot
                    .as_ref()
                    .and_then(|snapshot| hours::as_on_sign(snapshot.tags.get("opening_hours")?)),
                tags: snapshot.map(|snapshot| snapshot.tags).unwrap_or_default(),
                kind: place.kind,
                replaces: replaced.remove(&ticket.id),
            }),
            changes: changes.remove(&ticket.id).unwrap_or_default(),
            id: ticket.id,
            state: ticket.state,
            revision: ticket.revision,
        }
    };
    Ok(tickets::of_walk(tx, walk_id)
        .await?
        .into_iter()
        .map(view)
        .collect())
}

/// Why the background work failed, in words for the mapper.
fn explain(code: &str) -> &'static str {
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
        "crashed" => "The service stopped while it worked on this photo.",
        "osm_unavailable" => "The map data service did not answer.",
        _ => "Something went wrong; see the service log.",
    }
}

const NOT_CONNECTED: &str = "Sign in with OpenStreetMap again to send this.";

/// Why a place is not sent yet, or why it has to be checked again, and whether that is an error. See
/// `problem_is_error` of the ticket.
fn why_not_sent(code: &str) -> (&'static str, bool) {
    match code {
        "changed" => ("The map changed, so check it again.", false),
        "in_use" => (
            "That pin is part of a building, so it can't be replaced.",
            true,
        ),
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

async fn view(context: &Shared, id: &str) -> Result<Json<json::Ticket>, Problem> {
    let mut tx = context.store.read().await?;
    let ticket = tickets::get(&mut tx, id)
        .await?
        .ok_or(app::Error::NoTicket)?;
    let all = of_walk(context, &mut tx, &ticket.walk_id).await?;
    let ticket = all.into_iter().find(|ticket| ticket.id == id);
    Ok(Json(ticket.ok_or(app::Error::NoTicket)?))
}

async fn show(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
) -> Result<Json<json::Ticket>, Problem> {
    view(&context, &id).await
}

async fn places_near(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
) -> Result<Json<json::Places>, Problem> {
    let found = review::around(&context.store, &id, REACH).await?;
    let facts = {
        let mut tx = context.store.read().await?;
        readings::facts_of_ticket(&mut tx, &id).await?
    };
    let view = |(place, distance_m): (Element, f64)| {
        let mut place = json::Place {
            object: place.object,
            location: location((place.lat, place.lon)),
            tags: place.tags,
            distance_m,
            chance: None,
            same_hours: None,
            hours: None,
        };
        compare_hours(&mut place, &facts);
        place
    };
    Ok(Json(json::Places {
        places: found.places.into_iter().map(view).collect(),
        addresses: found.addresses,
    }))
}

/// The ID that the app gave a decision, if it did.
struct CommandId(Option<String>);

impl<S: Send + Sync> FromRequestParts<S> for CommandId {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Problem> {
        let Some(id) = parts.headers.get(COMMAND_HEADER) else {
            return Ok(Self(None));
        };
        let id = id.to_str().ok().and_then(|id| Uuid::parse_str(id).ok());
        let id = id.ok_or_else(|| Problem::malformed("the ID of a decision must be a UUID"))?;
        Ok(Self(Some(id.to_string())))
    }
}

impl CommandId {
    fn at(&self, expected_revision: i64) -> review::Command<'_> {
        review::Command {
            id: self.0.as_deref(),
            expected_revision,
        }
    }
}

/// The ticket after a decision, and the revision that the decision led to.
type Decided = ([(&'static str, String); 1], Json<json::Ticket>);

async fn decided(context: &Shared, id: &str, revision: i64) -> Result<Decided, Problem> {
    let ticket = view(context, id).await?;
    Ok(([(REVISION_HEADER, revision.to_string())], ticket))
}

async fn answer_place(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    command: CommandId,
    Body(body): Body<json::AnswerPlace>,
) -> Result<Decided, Problem> {
    let answer = review::Answer {
        answer: body.answer,
        object: body.object,
        replaces: body.replaces,
        location: body.location.map(|location| (location.lat, location.lon)),
        kind: body.kind,
    };
    let command = command.at(body.expected_revision);
    let revision = review::answer_place(&context.store, &id, command, &answer, app::now()).await?;
    decided(&context, &id, revision).await
}

async fn decide(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    command: CommandId,
    Body(body): Body<json::Decide>,
) -> Result<Decided, Problem> {
    let revision = review::decide(
        &context.store,
        &id,
        command.at(body.expected_revision),
        &body.key,
        body.decision,
        body.value.as_deref(),
        app::now(),
    )
    .await?;
    decided(&context, &id, revision).await
}

async fn done(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    command: CommandId,
    Body(body): Body<json::AtRevision>,
) -> Result<Decided, Problem> {
    let revision = review::done(
        &context.store,
        &id,
        command.at(body.expected_revision),
        app::now(),
    )
    .await?;
    context.send.notify_one();
    decided(&context, &id, revision).await
}

async fn skip(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    command: CommandId,
    Body(body): Body<json::AtRevision>,
) -> Result<Decided, Problem> {
    let revision = review::skip(
        &context.store,
        &id,
        command.at(body.expected_revision),
        app::now(),
    )
    .await?;
    decided(&context, &id, revision).await
}

async fn reopen(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    command: CommandId,
    Body(body): Body<json::AtRevision>,
) -> Result<Decided, Problem> {
    let revision = review::reopen(
        &context.store,
        &id,
        command.at(body.expected_revision),
        app::now(),
    )
    .await?;
    decided(&context, &id, revision).await
}

async fn retry(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
) -> Result<StatusCode, Problem> {
    app::retry(&context.store, &id, app::now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    expected_revision: i64,
}

async fn remove(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    Params(params): Params<Revision>,
) -> Result<StatusCode, Problem> {
    app::delete_ticket(&context.store, &id, params.expected_revision).await?;
    Ok(StatusCode::NO_CONTENT)
}
