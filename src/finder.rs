//! Finds the place in OpenStreetMap that a ticket's photos show.

use std::{sync::Arc, time::Duration};

use pinhole_ai::{cloudflare, find::Match};
use pinhole_api::{Nearby, PlaceAnswer, TicketState};
use serde_json::{Value, json};

use crate::{
    app::{new_id, now},
    budget::{Budget, Use},
    gateway::Gateway,
    places::{
        self, Element, Point, matcher,
        overpass::{Area, Overpass},
    },
    queue::{Failure, Work, millis},
    remote::RemoteError,
    review,
    store::{
        Store,
        budgets::{self, Answer},
        jobs::{self, Job, JobKind},
        places::{self as stored, NewSearch},
        readings,
        tickets::{self, Actor, Placed, Ticket},
    },
};

/// Phones often reuse an old position, so look much further than a street is wide.
pub const REACH: f64 = 300.0;
/// What is read around each photo. The rest is for the doors next to it, which then need no request.
const RADIUS: u32 = 340;
/// What the model gets to choose from.
const NEAR: f64 = 250.0;
const MOST: usize = 120;
/// How many places the mapper sees first.
const SHOWN: usize = 6;
/// How long a walk's surroundings are used before they are read again.
const FRESH: Duration = Duration::from_secs(12 * 60 * 60);
/// How long to wait while other requests of the same mapper hold the rest of their budget.
const BUSY: Duration = Duration::from_secs(5);

pub struct Finder {
    pub store: Arc<Store>,
    pub overpass: Overpass,
    pub gateway: Gateway,
    pub model: String,
    pub budget: Budget,
}

fn nearby((place, distance): &(Element, f64)) -> Nearby {
    Nearby {
        object: place.object,
        tags: place.tags.clone(),
        distance_m: *distance,
    }
}

impl Work for Finder {
    const KIND: JobKind = JobKind::FindPlace;
    // One at a time, so that the first photo of a walk fetches the map for all others.
    const AT_ONCE: usize = 1;

    async fn work(&self, job: &Job) -> Result<(), Failure> {
        let (ticket, facts) = {
            let mut tx = self.store.read().await?;
            let ticket = tickets::get(&mut tx, &job.ticket_id).await?;
            let facts = readings::facts_of_ticket(&mut tx, &job.ticket_id).await?;
            (ticket, facts)
        };
        // Without a ticket there is no job either.
        let Some(ticket) = ticket else { return Ok(()) };
        let Some(point) = ticket.location else {
            return Err(anyhow::anyhow!("the ticket has no location").into());
        };
        let area = self.area(&ticket, point).await?;
        let mut near = places::near(&area.places, point, NEAR);
        let all = near.len();
        near.truncate(MOST);

        let places: Vec<_> = near.iter().map(nearby).collect();
        let started = std::time::Instant::now();
        let found = match cloudflare::find_place(&self.model, &facts, &places) {
            Some(question) => self.ask(job, &question, &places).await?,
            None => None,
        };
        let ms = started.elapsed().as_millis();

        let get = |object| near.iter().find(|(place, _)| place.object == object);
        let mut candidates: Vec<(&Element, f64, Option<f64>)> = match &found {
            Some(found) => found
                .places
                .iter()
                .filter_map(|(object, chance)| {
                    let (place, distance) = get(*object)?;
                    Some((place, *distance, Some(*chance)))
                })
                .collect(),
            None => near
                .iter()
                .map(|(place, distance)| (place, *distance, None))
                .collect(),
        };
        candidates.truncate(SHOWN);
        let best = candidates.first().map(|(place, ..)| *place);
        let verdict = found
            .as_ref()
            .map(|found| matcher::verdict(found, &facts, best.map(|place| &place.tags)));

        let (mut tx, time) = (self.store.write().await?, now());
        if !jobs::succeed(&mut tx, &job.id, time).await? {
            return Ok(tx.commit().await?);
        }
        let search_id = new_id();
        let search = NewSearch {
            id: &search_id,
            ticket_id: &ticket.id,
            point,
            radius: RADIUS,
            as_of: area.as_of.as_deref(),
            hidden: all - candidates.len(),
            model: found.as_ref().map(|_| self.model.as_str()),
            none_chance: found.as_ref().map(|found| found.none_chance),
            answer: verdict.map(|verdict| verdict.answer),
            kind: found.as_ref().and_then(|found| found.kind.as_deref()),
            candidates,
        };
        stored::add_search(&mut tx, &search, time).await?;
        tickets::set_search(&mut tx, &ticket.id, &search_id).await?;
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
            review::place(&mut tx, &ticket.id, &placed, Some(place), time).await?;
        } else {
            tickets::set_state(&mut tx, &ticket.id, TicketState::NeedsChoice, time).await?;
        }
        let detail = json!({ "settled": settled.is_some() });
        tickets::add_event(
            &mut tx,
            &ticket.id,
            Actor::Worker,
            "place_searched",
            &detail,
            time,
        )
        .await?;
        tx.commit().await?;
        // No names or places in the log.
        tracing::info!(
            ticket = ticket.id,
            ms,
            places = near.len(),
            asked = found.is_some(),
            settled = settled.is_some(),
            "looked for a place"
        );
        Ok(())
    }
}

impl Finder {
    /// Which of these places is on the sign, or None if the mapper's budget is used up. Then they
    /// choose from the places without a suggestion.
    async fn ask(
        &self,
        job: &Job,
        question: &Value,
        places: &[Nearby],
    ) -> Result<Option<Match>, Failure> {
        let kind = Use::FindPlace;
        let mut tx = self.store.write().await?;
        let answer = budgets::reserve(&mut tx, &job.ticket_id, &self.budget, kind, now()).await?;
        tx.commit().await?;
        let reserved = match answer {
            Answer::Reserved(id) => id,
            Answer::Later => return Err(Failure::NotYet(BUSY)),
            Answer::UsedUp => return Ok(None),
        };
        let path = cloudflare::path(kind, &self.model);
        let answer = self.gateway.post(path, question).await;
        let tokens = |raw: &Value| cloudflare::tokens(kind, &self.model, raw);
        let cost = match &answer {
            Ok(raw) => self.budget.cost(kind, tokens(raw)),
            Err(error) => self.budget.cost_of_failure(kind, error),
        };
        let mut tx = self.store.write().await?;
        budgets::settle(&mut tx, reserved, cost).await?;
        tx.commit().await?;
        let raw = answer?;
        let tokens = tokens(&raw);
        tracing::info!(
            ticket = job.ticket_id,
            input = tokens.input,
            output = tokens.output,
            cost,
            "asked for a place"
        );
        let found = cloudflare::place_found(&raw, places);
        Ok(Some(found.map_err(|why| RemoteError::unusable(&why))?))
    }

    /// The walk's surroundings: the stored ones if they include this point. Otherwise, only what is
    /// around the new photos is read, because a walk often arrives one photo after the other.
    async fn area(&self, ticket: &Ticket, point: Point) -> Result<Area, Failure> {
        let since = now() - millis(FRESH);
        // One from before the app asked for houses is read again.
        let has_houses = |area: &Area| area.houses.is_some();
        let points = {
            let mut tx = self.store.read().await?;
            let mut points = stored::points_of_walk(&mut tx, &ticket.walk_id).await?;
            let known = stored::area(&mut tx, &ticket.walk_id, since).await?;
            if let Some(area) = known.filter(has_houses) {
                if area.covers(point, REACH) {
                    return Ok(area);
                }
                points.retain(|point| !area.covers(*point, REACH));
            }
            points
        };
        let started = std::time::Instant::now();
        let area = self.overpass.area(&points, RADIUS).await?;
        tracing::info!(
            points = points.len(),
            places = area.places.len(),
            ms = started.elapsed().as_millis(),
            "read the map around a walk"
        );
        let mut tx = self.store.write().await?;
        // Read again, because a place may have been sent in the meantime.
        let known = stored::area(&mut tx, &ticket.walk_id, since).await?;
        let area = match known.filter(has_houses) {
            Some(mut known) => {
                known.add(area);
                stored::extend_area(&mut tx, &ticket.walk_id, &known).await?;
                known
            }
            None => {
                stored::set_area(&mut tx, &new_id(), &ticket.walk_id, &area, now()).await?;
                area
            }
        };
        tx.commit().await?;
        Ok(area)
    }
}
