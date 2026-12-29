//! Finds the place in OpenStreetMap that a ticket's photos show.

use std::{sync::Arc, time::Duration};

use anyhow::Context as _;
use pinhole_ai::cloudflare;
use pinhole_api::{Match, Nearby};
use serde_json::Value;

use crate::{
    app::now,
    budget::{Budget, Use},
    gateway::Gateway,
    queue::{Failure, Work},
    remote::RemoteError,
    store::{
        Store,
        budgets::{self, Reserved},
        jobs::{Job, JobKind},
        tickets,
    },
    surroundings::Surroundings,
    work,
};

/// How long to wait while other requests of the same mapper hold the rest of their budget.
const BUSY: Duration = Duration::from_secs(5);

pub struct Finder {
    pub store: Arc<Store>,
    pub surroundings: Surroundings,
    pub gateway: Gateway,
    pub model: String,
    pub budget: Budget,
}

impl Work for Finder {
    const KIND: JobKind = JobKind::FindPlace;
    // One at a time, so that the first photo of a walk fetches the map for all others.
    const AT_ONCE: usize = 1;

    async fn work(&self, job: &Job) -> Result<(), Failure> {
        let ticket = tickets::get(&mut *self.store.read().await?, &job.ticket_id).await?;
        // Without a ticket there is no job either.
        let Some(ticket) = ticket else { return Ok(()) };
        let Some(point) = ticket.location else {
            return Err(anyhow::anyhow!("the ticket has no location").into());
        };
        while self.surroundings.known(&ticket, point).await?.is_none() {
            let mut flight = self.surroundings.fetch(&ticket.walk_id);
            let landed = flight.wait(Duration::MAX).await;
            landed.context("cannot read the map around a walk")??;
        }
        let to_find = work::to_find(&self.store, &ticket.id).await;
        let to_find = to_find.map_err(anyhow::Error::from)?;
        let to_find = to_find.context("the surroundings are gone")?;
        let places = &to_find.places;
        let found = match cloudflare::find_place(&self.model, &to_find.facts, places) {
            Some(question) => self.ask(job, &question, places).await?,
            None => None,
        };
        let mut tx = self.store.write().await?;
        work::place_found(&mut tx, &job.id, &ticket.id, found.as_ref(), now())
            .await
            .map_err(anyhow::Error::from)?;
        Ok(tx.commit().await?)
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
        let answer = budgets::reserve(&mut tx, &job.id, &self.budget, kind, now()).await?;
        tx.commit().await?;
        let reserved = match answer {
            Reserved::Yes(id) => id,
            Reserved::Later => return Err(Failure::NotYet(BUSY)),
            Reserved::UsedUp => return Ok(None),
        };
        let path = cloudflare::path(kind, &self.model);
        let answer = self.gateway.post(path, question.to_string().into()).await;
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
        let found = cloudflare::place_found(&self.model, &raw, places);
        Ok(Some(found.map_err(|why| RemoteError::unusable(&why))?))
    }
}
