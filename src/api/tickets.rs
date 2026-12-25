//! One ticket: its place, its changes and what the mapper decides.

use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{delete, get, post, put},
};
use osm_companion_api as json;
use serde::Deserialize;

use super::{
    Shared,
    auth::OwnTicket,
    error::{Body, Params, Problem},
};
use crate::{
    app,
    places::{Element, Point},
    review,
    rules::hours::{self, Comparison},
    store::{
        Tx, edits, jobs, photos, places, readings, sending,
        tickets::{self, Ticket},
        users,
    },
};

/// How far away the places are that the mapper can choose from.
const REACH: f64 = 300.0;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/tickets/{id}", delete(remove).get(show))
        .route("/tickets/{id}/retry", post(retry))
        .route("/tickets/{id}/places", get(places_near))
        .route("/tickets/{id}/place", post(answer_place))
        .route("/tickets/{id}/location", put(set_location))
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
        .find_map(|fact| fact.hours.as_ref())?;
    match hours::compare(sign, Some(tags.get("opening_hours")?))? {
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
pub async fn of_walk(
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
    for change in changes.values_mut().flatten() {
        if change.key == "opening_hours" {
            change.old_hours = change.old.as_deref().and_then(hours::as_on_sign);
            change.new_hours = change.value.as_deref().and_then(hours::as_on_sign);
        }
    }
    for (ticket_id, suggestion) in &mut suggestions {
        let facts = facts.get(ticket_id).map_or(&[][..], Vec::as_slice);
        for place in &mut suggestion.places {
            compare_hours(place, facts);
        }
    }
    let view = |ticket: Ticket| {
        let progress = progress.remove(&ticket.id);
        let snapshot = snapshots.remove(&ticket.id);
        json::Ticket {
            photos: photos.remove(&ticket.id).unwrap_or_default(),
            location: ticket.location.map(location),
            reading: progress
                .as_ref()
                .map_or(json::ReadingState::Waiting, jobs::Progress::reading),
            stuck: progress.as_ref().is_some_and(jobs::Progress::stuck),
            problem: match (ticket.state, &ticket.send_problem) {
                (json::TicketState::Ready, _) if !is_connected => Some(NOT_CONNECTED.to_owned()),
                (_, Some(code)) => Some(why_not_sent(code).to_owned()),
                (json::TicketState::Working, None) => progress
                    .and_then(|progress| progress.error_code)
                    .map(|code| explain(&code).to_owned()),
                _ => None,
            },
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
        "not_allowed" => "The AI service refused access, or the budget is used up.",
        "too_long" | "bad_answer" => "The AI gave an unusable answer.",
        "refused" => "The AI refused to read this photo.",
        "photo_purged" => "The photo was deleted.",
        "osm_unavailable" => "The map data service did not answer.",
        _ => "Something went wrong; see the service log.",
    }
}

const NOT_CONNECTED: &str = "Sign in with OpenStreetMap again to send this.";

/// Why a place is not sent yet, or why it has to be checked again.
fn why_not_sent(code: &str) -> &'static str {
    match code {
        "changed" => "The map changed, so check it again.",
        "in_use" => "That pin is part of a building, so it can't be replaced.",
        "not_allowed" => "OpenStreetMap refused your account. Sign in again.",
        "limit" => "OpenStreetMap wants a break. The app goes on later.",
        "unavailable" => "OpenStreetMap did not answer. The app keeps trying.",
        "uncertain" => "The connection was lost. The app is finding out whether it arrived.",
        _ => "OpenStreetMap did not accept this.",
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
    let found = review::places_near(&context.store, &id, REACH).await?;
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
    let places = found.into_iter().map(view).collect();
    Ok(Json(json::Places { places }))
}

async fn answer_place(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    Body(body): Body<json::AnswerPlace>,
) -> Result<Json<json::Ticket>, Problem> {
    let answer = review::Answer {
        answer: body.answer,
        object: body.object,
        replaces: body.replaces,
        location: body.location.map(|location| (location.lat, location.lon)),
        kind: body.kind,
    };
    let revision = body.expected_revision;
    review::answer_place(&context.store, &id, revision, &answer, app::now()).await?;
    view(&context, &id).await
}

async fn set_location(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    Body(body): Body<json::SetLocation>,
) -> Result<Json<json::Ticket>, Problem> {
    let point = (body.location.lat, body.location.lon);
    review::set_location(
        &context.store,
        &id,
        body.expected_revision,
        point,
        app::now(),
    )
    .await?;
    context.wake.notify_waiters();
    view(&context, &id).await
}

async fn decide(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    Body(body): Body<json::Decide>,
) -> Result<Json<json::Ticket>, Problem> {
    review::decide(
        &context.store,
        &id,
        body.expected_revision,
        &body.key,
        body.decision,
        body.value.as_deref(),
        app::now(),
    )
    .await?;
    view(&context, &id).await
}

async fn done(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    Body(body): Body<json::AtRevision>,
) -> Result<Json<json::Ticket>, Problem> {
    review::done(&context.store, &id, body.expected_revision, app::now()).await?;
    context.send.notify_one();
    view(&context, &id).await
}

async fn skip(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    Body(body): Body<json::AtRevision>,
) -> Result<Json<json::Ticket>, Problem> {
    review::skip(&context.store, &id, body.expected_revision, app::now()).await?;
    view(&context, &id).await
}

async fn reopen(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
    Body(body): Body<json::AtRevision>,
) -> Result<Json<json::Ticket>, Problem> {
    review::reopen(&context.store, &id, body.expected_revision, app::now()).await?;
    view(&context, &id).await
}

async fn retry(
    State(context): State<Shared>,
    OwnTicket(id): OwnTicket,
) -> Result<StatusCode, Problem> {
    app::retry(&context.store, &id, app::now()).await?;
    context.wake.notify_waiters();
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
