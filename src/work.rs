//! What phones do with the AI: handing out what is left to do, and storing what comes back.
//! See docs/reading.md.

use std::time::Duration;

use pinhole_ai::read;
use pinhole_api::{
    AskForWork, Failed, Match, Models, NewReading, PlaceAnswer, Task, TicketState, ToFind, ToRead,
    Work,
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    app::{Error, Result, millis, new_id},
    budget::Budget,
    gateway::AI_LIMIT,
    places::{Element, matcher},
    review,
    store::{
        Store, Tx, answers, budgets,
        jobs::{self, JobKind},
        photos,
        places::{self as stored, NewSearch},
        readings,
        tickets::{self, Actor, Placed},
        users,
    },
    surroundings::{Near, RADIUS},
};

/// For how long a job belongs to a phone that says nothing any more. The phone reports at least once a
/// minute, so this is for one that was closed. The same phone gets its jobs back at once.
pub const LEASE: Duration = Duration::from_secs(3 * 60);
/// No phone needs more at once.
const MOST: u32 = 8;
/// How long a job may wait for its next try.
const LONGEST_PAUSE: u64 = 24 * 60 * 60 * 1000;
/// How many places the mapper sees first.
const SHOWN: usize = 6;

/// Hands out what one phone of a user can do now. With `own_ai`, it wants to ask an AI of its own, for
/// which our budget and models do not matter.
pub async fn hand_out(
    store: &Store,
    user_id: &str,
    ask: &AskForWork,
    budget: &Budget,
    models: Models,
    own_ai: bool,
    now: i64,
) -> Result<Work> {
    if Uuid::parse_str(&ask.phone).is_err() {
        return Err(Error::InvalidValue("the ID of a phone must be a UUID"));
    }
    let mut tx = store.write().await?;
    let until = now + millis(LEASE);
    jobs::renew(&mut tx, user_id, &ask.phone, &ask.doing, until, now).await?;
    let user = users::get(&mut tx, user_id).await?;
    let own_ai = own_ai && user.as_ref().is_some_and(|user| user.may_use_chatgpt);
    let used_up = match user {
        _ if own_ai => false,
        Some(user) => {
            let balance = budgets::balance(&mut tx, user.osm_id, budget).await?;
            balance.is_used_up(budget)
        }
        None => true,
    };
    let mut handed = Vec::new();
    for (kind, most) in [
        // First, because the mapper gets something to do from it.
        (JobKind::FindPlace, ask.finds),
        (JobKind::ReadPhotos, if used_up { 0 } else { ask.reads }),
    ] {
        let most = most.min(MOST);
        handed.extend(jobs::hand_out(&mut tx, user_id, &ask.phone, kind, most, until, now).await?);
    }
    let mut tasks = Vec::new();
    for job in handed {
        let photo = match job.kind {
            JobKind::ReadPhotos => {
                let unread = photos::unread(&mut tx, &job.ticket_id).await?;
                let Some((id, sha256)) = unread.into_iter().next() else {
                    // It was read before the job was cut off.
                    photos_read(&mut tx, &job.id, &job.ticket_id, now).await?;
                    continue;
                };
                Some(ToRead { id, sha256 })
            }
            _ => None,
        };
        tasks.push(Task {
            id: job.id,
            ticket_id: job.ticket_id,
            photo,
            failures: job.attempts,
            asked: job.has_answer,
        });
    }
    let live = jobs::live_of_user(&mut tx, user_id).await?;
    tx.commit().await?;
    let can_be_done = |job: &&jobs::Live| {
        let waits_for_money = job.error_code.as_deref() == Some(AI_LIMIT) && job.run_after > now;
        !(waits_for_money || used_up && job.kind == JobKind::ReadPhotos && job.phone.is_none())
    };
    // Those of this phone are no news, and neither is what is due but was more than it asked for.
    let next = live
        .iter()
        .filter(|job| !(used_up && job.kind == JobKind::ReadPhotos && job.phone.is_none()))
        .filter(|job| job.phone.as_deref() != Some(ask.phone.as_str()))
        .map(|job| job.leased_until.unwrap_or(job.run_after))
        .filter(|at| *at > now)
        .min();
    Ok(Work {
        left: u32::try_from(live.iter().filter(can_be_done).count()).unwrap_or(u32::MAX),
        again_in_ms: next.and_then(|at| u64::try_from(at - now).ok()),
        tasks,
        models,
        own_ai,
    })
}

/// The next step after a photo was read. Nothing happens if the job is over.
pub async fn photos_read(tx: &mut Tx, job_id: &str, ticket_id: &str, now: i64) -> sqlx::Result<()> {
    if !jobs::succeed(tx, job_id, now).await? {
        return Ok(());
    }
    let is_done = photos::unread(tx, ticket_id).await?.is_empty();
    let next = if is_done {
        JobKind::FindPlace
    } else {
        JobKind::ReadPhotos
    };
    jobs::enqueue(tx, &new_id(), ticket_id, next, &json!({}), now).await?;
    tickets::set_state(tx, ticket_id, TicketState::Working, now).await?;
    if is_done {
        tickets::add_event(tx, ticket_id, Actor::Worker, "photos_read", &json!({}), now).await?;
    }
    Ok(())
}

/// The ticket of a job of this kind that is not over yet.
async fn ticket_of(tx: &mut Tx, user_id: &str, job_id: &str, wanted: JobKind) -> Result<String> {
    match jobs::live(tx, user_id, job_id).await? {
        Some((ticket_id, kind)) if kind == wanted => Ok(ticket_id),
        _ => Err(Error::NoTask),
    }
}

/// Stores what a phone read on a photo, and queues the search for its place.
pub async fn read(
    store: &Store,
    user_id: &str,
    job_id: &str,
    reading: &NewReading,
    now: i64,
) -> Result<()> {
    read::check(&reading.facts).map_err(Error::InvalidValue)?;
    let is_hash = reading.sent_sha256.len() == 64
        && reading.sent_sha256.bytes().all(|b| b.is_ascii_hexdigit());
    if !is_hash || !is_model(&reading.model) {
        return Err(Error::InvalidValue("not a reading of a model"));
    }
    let mut tx = store.write().await?;
    let ticket_id = ticket_of(&mut tx, user_id, job_id, JobKind::ReadPhotos).await?;
    let unread = photos::unread(&mut tx, &ticket_id).await?;
    if !unread.iter().any(|(id, _)| *id == reading.photo_id) {
        return Err(Error::InvalidValue("not the photo of this task"));
    }
    let reading_id = new_id();
    readings::add(&mut tx, &reading_id, job_id, reading, now).await?;
    for fact in &reading.facts {
        readings::add_fact(&mut tx, &new_id(), &reading_id, fact).await?;
    }
    readings::use_for(&mut tx, &reading_id, &ticket_id, &reading.photo_id).await?;
    answers::delete(&mut tx, job_id).await?;
    photos_read(&mut tx, job_id, &ticket_id, now).await?;
    tx.commit().await?;
    tracing::info!(
        ticket = ticket_id,
        facts = reading.facts.len(),
        "a photo was read"
    );
    Ok(())
}

fn is_model(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && name.bytes().all(|byte| byte.is_ascii_graphic())
}

/// What a phone needs to find the place of a ticket. None if its surroundings are not stored.
pub async fn to_find(store: &Store, ticket_id: &str) -> Result<Option<ToFind>> {
    let mut tx = store.read().await?;
    let ticket = tickets::get(&mut tx, ticket_id).await?;
    let ticket = ticket.ok_or(Error::NoTicket)?;
    let area = stored::area(&mut tx, &ticket.walk_id, 0).await?;
    let Some((point, area)) = ticket.location.zip(area) else {
        return Ok(None);
    };
    Ok(Some(ToFind {
        facts: readings::facts_of_ticket(&mut tx, ticket_id).await?,
        places: Near::of(&area, point).view(),
    }))
}

/// Stores what a phone found out about the place of a ticket.
pub async fn found(
    store: &Store,
    user_id: &str,
    job_id: &str,
    found: Option<&Match>,
    now: i64,
) -> Result<()> {
    if found.is_some_and(|found| !is_possible(found)) {
        return Err(Error::InvalidValue("not a match of a model"));
    }
    let mut tx = store.write().await?;
    let ticket_id = ticket_of(&mut tx, user_id, job_id, JobKind::FindPlace).await?;
    answers::delete(&mut tx, job_id).await?;
    place_found(&mut tx, job_id, &ticket_id, found, now).await?;
    tx.commit().await?;
    Ok(())
}

fn is_possible(found: &Match) -> bool {
    let is_chance = |chance: f64| (0.0..=1.0).contains(&chance);
    let kinds = pinhole_api::kinds::KINDS;
    let is_kind = |kind: &str| kinds.iter().any(|(known, _)| *known == kind);
    is_model(&found.model)
        && found.places.len() <= 1000
        && found.places.iter().all(|(_, chance)| is_chance(*chance))
        && is_chance(found.none_chance)
        && found.kind.as_deref().is_none_or(is_kind)
}

/// Settles which place a ticket shows, or leaves it to the mapper. Nothing happens if the job is over.
pub async fn place_found(
    tx: &mut Tx,
    job_id: &str,
    ticket_id: &str,
    found: Option<&Match>,
    now: i64,
) -> Result<()> {
    if !jobs::succeed(tx, job_id, now).await? {
        return Ok(());
    }
    let ticket = tickets::get(tx, ticket_id).await?;
    let ticket = ticket.ok_or(Error::NoTicket)?;
    let point = ticket.location.ok_or(Error::NoLocation)?;
    let area = stored::area(tx, &ticket.walk_id, 0).await?;
    let area = area.ok_or(Error::InvalidValue("ask for the places first"))?;
    let facts = readings::facts_of_ticket(tx, ticket_id).await?;
    let near = Near::of(&area, point);
    let all = near.places.len() + near.left_out.len();
    let get = |object| {
        let mut places = near.places.iter();
        places.find(|(place, _)| place.object == object)
    };
    let mut candidates: Vec<(&Element, f64, Option<f64>)> = match found {
        Some(found) => {
            let mut chances = found.places.clone();
            // Stable, so equal chances stay sorted by distance.
            chances.sort_by(|a, b| b.1.total_cmp(&a.1));
            chances.dedup_by_key(|(object, _)| *object);
            chances
                .into_iter()
                .filter_map(|(object, chance)| {
                    let (place, distance) = get(object)?;
                    Some((place, *distance, Some(chance)))
                })
                .collect()
        }
        None => near
            .places
            .iter()
            .map(|(place, distance)| (place, *distance, None))
            .collect(),
    };
    candidates.truncate(SHOWN);
    let best = candidates.first().map(|(place, ..)| *place);
    let verdict = found.map(|found| {
        let is_other = |place: &&Element| best.is_none_or(|best| best.object != place.object);
        let around = near.places.iter().chain(&near.left_out);
        let others = around.map(|(place, _)| place).filter(is_other);
        let others = others.map(|place| &place.tags);
        matcher::verdict(found, &facts, best.map(|place| &place.tags), others)
    });
    let search_id = new_id();
    let search = NewSearch {
        id: &search_id,
        ticket_id,
        point,
        radius: RADIUS,
        as_of: area.as_of.as_deref(),
        hidden: all - candidates.len(),
        model: found.map(|found| found.model.as_str()),
        none_chance: found.map(|found| found.none_chance),
        answer: verdict.map(|verdict| verdict.answer),
        kind: found.and_then(|found| found.kind.as_deref()),
        candidates,
    };
    stored::add_search(tx, &search, now).await?;
    tickets::set_search(tx, ticket_id, &search_id).await?;
    let settled = best.filter(|_| verdict.is_some_and(|verdict| verdict.settled));
    if let Some(place) = settled {
        let placed = Placed {
            answer: PlaceAnswer::Same,
            by_app: true,
            object: Some(place.object),
            replaces: None,
            new_location: None,
            kind: None,
        };
        review::place(tx, ticket_id, &placed, Some(place), now).await?;
    } else {
        tickets::set_state(tx, ticket_id, TicketState::NeedsChoice, now).await?;
    }
    let detail = json!({ "settled": settled.is_some() });
    let event = "place_searched";
    tickets::add_event(tx, ticket_id, Actor::Worker, event, &detail, now).await?;
    // No names or places in the log.
    tracing::info!(
        ticket = ticket_id,
        places = near.places.len(),
        asked = found.is_some(),
        settled = settled.is_some(),
        "looked for a place"
    );
    Ok(())
}

/// A phone could not do a job.
pub async fn failed(
    store: &Store,
    user_id: &str,
    job_id: &str,
    why: &Failed,
    now: i64,
) -> Result<()> {
    let is_plain = |byte: u8| byte.is_ascii_lowercase() || byte == b'_';
    if why.code.is_empty() || why.code.len() > 40 || !why.code.bytes().all(is_plain) {
        return Err(Error::InvalidValue("not a code"));
    }
    let detail: String = why.detail.chars().take(300).collect();
    let mut tx = store.write().await?;
    let live = jobs::live(&mut tx, user_id, job_id).await?;
    let (ticket_id, kind) = live.ok_or(Error::NoTask)?;
    let pause = why.again_in_ms.map(|ms| ms.min(LONGEST_PAUSE) as i64);
    let next = pause.map(|pause| now + pause);
    jobs::give_back(&mut tx, job_id, next, why.counts, &why.code, &detail, now).await?;
    // It was of no use, so the next try needs a new one.
    answers::delete(&mut tx, job_id).await?;
    tx.commit().await?;
    tracing::warn!(
        kind = kind.as_str(),
        ticket = ticket_id,
        code = why.code,
        retry_in_ms = pause,
        detail,
        "a phone could not do a job"
    );
    Ok(())
}
