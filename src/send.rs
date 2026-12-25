//! Sends the checked places of a walk to OpenStreetMap, all in one changeset.
//!
//! Every object is read again right before. If someone changed the same details in the meantime,
//! the ticket goes back to the mapper. An upload whose answer got lost is looked up before
//! anything else is sent, so nothing is sent twice.

use std::collections::{BTreeMap, btree_map::Entry};

use osm_companion_api::{ObjectId, PlaceAnswer, Tags, TicketState};
use serde_json::json;

use crate::{
    app::{new_id, now},
    osm::{Object, Osm, Uploaded, change_document},
    remote::RemoteError,
    review,
    store::{
        Store,
        sending::{self, Approved, ApprovedChange, Unfinished},
        tickets::{self, Actor},
    },
};

/// How often to start over because someone else was faster.
const ATTEMPTS: usize = 3;

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("nothing is ready to be sent")]
    NothingReady,
    /// The upload may or may not have arrived. The next attempt starts by finding out.
    #[error("the connection was lost, so it is not certain that everything arrived")]
    Uncertain(RemoteError),
    #[error("OpenStreetMap did not accept it")]
    Remote(RemoteError),
    #[error("database error")]
    Database(#[from] sqlx::Error),
}

impl From<RemoteError> for SendError {
    fn from(error: RemoteError) -> Self {
        Self::Remote(error)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sent {
    /// Tickets that are now on the map.
    pub sent: usize,
    /// Tickets that the mapper has to check again, because the map changed.
    pub check_again: usize,
    /// OpenStreetMap's number of the changeset, if one was needed.
    pub changeset: Option<i64>,
}

/// What to upload, and which approvals each object belongs to.
#[derive(Default)]
struct Plan {
    objects: Vec<Object>,
    /// Approvals with the position of their object.
    parts: Vec<(Approved, usize)>,
}

enum Upload {
    Arrived,
    /// Nothing was changed, because an object is newer than the one that was read.
    Outdated(RemoteError),
}

/// Applies approved changes to an object's current tags. False if they were all there already,
/// and an error if someone else changed the same detail.
fn apply(tags: &mut Tags, changes: &[ApprovedChange]) -> Result<bool, ()> {
    let mut changed = false;
    for change in changes {
        let current = tags.get(&change.key);
        if current == change.new.as_ref() {
            continue;
        }
        if change.key.starts_with("check_date") {
            // Dates in this form can be compared as text. A later check is even better.
            if current > change.new.as_ref() {
                continue;
            }
        } else if current != change.old.as_ref() {
            return Err(());
        }
        match &change.new {
            Some(new) => tags.insert(change.key.clone(), new.clone()),
            None => tags.remove(&change.key),
        };
        changed = true;
    }
    Ok(changed)
}

/// Summarizes a walk in the words that other mappers will read.
pub fn default_comment(approved: &[Approved]) -> String {
    let count = |wanted: &dyn Fn(&Approved) -> bool| approved.iter().filter(|a| wanted(a)).count();
    let is = |answer| move |a: &Approved| a.payload.answer == answer;
    let only_dates = |a: &Approved| {
        a.payload
            .changes
            .iter()
            .all(|change| change.key.starts_with("check_date"))
    };
    let new = count(&is(PlaceAnswer::New));
    let closed = count(&is(PlaceAnswer::Gone));
    let confirmed = count(&|a| only_dates(a) && a.payload.answer != PlaceAnswer::New);
    let updated = approved.len() - new - closed - confirmed;
    let parts: Vec<_> = [
        (updated, "updated"),
        (new, "added"),
        (closed, "closed"),
        (confirmed, "confirmed"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    format!(
        "Survey of shops and services from photos of their signs: {}",
        parts.join(", ")
    )
}

pub async fn send(
    store: &Store,
    osm: &Osm,
    walk_id: &str,
    comment: &str,
) -> Result<Sent, SendError> {
    let sender = Sender {
        store,
        osm,
        walk_id,
        comment,
    };
    let mut total = Sent::default();
    sender.settle(&mut total).await?;
    let mut outdated = None;
    for _ in 0..ATTEMPTS {
        let ready = {
            let mut tx = store.read().await?;
            sending::ready(&mut tx, walk_id).await?
        };
        if ready.is_empty() {
            break;
        }
        let plan = sender.plan(ready, &mut total).await?;
        if plan.objects.is_empty() {
            outdated = None;
            break;
        }
        match sender.upload(&plan, &mut total).await? {
            Upload::Arrived => {
                outdated = None;
                break;
            }
            Upload::Outdated(error) => outdated = Some(error),
        }
    }
    match outdated {
        Some(error) => Err(error.into()),
        None if total == Sent::default() => Err(SendError::NothingReady),
        None => Ok(total),
    }
}

struct Sender<'a> {
    store: &'a Store,
    osm: &'a Osm,
    walk_id: &'a str,
    comment: &'a str,
}

impl Sender<'_> {
    /// Finds out what became of earlier uploads without a known end.
    async fn settle(&self, total: &mut Sent) -> Result<(), SendError> {
        let unfinished = {
            let mut tx = self.store.read().await?;
            sending::unfinished(&mut tx, self.walk_id).await?
        };
        for changeset in unfinished {
            self.look_up(&changeset, total).await?;
        }
        Ok(())
    }

    /// Returns whether the changeset's upload has arrived.
    async fn look_up(&self, changeset: &Unfinished, total: &mut Sent) -> Result<bool, SendError> {
        let contents = match changeset.osm_id {
            Some(osm_id) => {
                // After closing it, an upload that is still on its way cannot arrive any more.
                self.osm.close(osm_id).await.map_err(SendError::Uncertain)?;
                let contents = self.osm.contents(osm_id).await;
                contents.map_err(SendError::Uncertain)?
            }
            None => Vec::new(),
        };
        if contents.is_empty() {
            self.failed(&changeset.id, "nothing was uploaded").await?;
            return Ok(false);
        }
        // Uploads are applied completely or not at all.
        let approved = {
            let mut tx = self.store.read().await?;
            sending::of_changeset(&mut tx, &changeset.id).await?
        };
        let find = |approved: &Approved| {
            let object = contents
                .iter()
                .find(|object| match approved.payload.object {
                    Some(name) => object.name() == name,
                    None => object.version == 1 && object.tags == new_tags(approved),
                })?;
            Some(Uploaded {
                old_id: object.id,
                object: object.name(),
                version: object.version,
            })
        };
        let results = approved.iter().map(|a| (a, find(a))).collect();
        self.arrived(&changeset.id, results, total).await?;
        total.changeset = changeset.osm_id;
        Ok(true)
    }

    async fn failed(&self, changeset_id: &str, why: &str) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        sending::end_changeset(&mut tx, changeset_id, Some(why), now()).await?;
        tx.commit().await
    }

    async fn arrived(
        &self,
        changeset_id: &str,
        results: Vec<(&Approved, Option<Uploaded>)>,
        total: &mut Sent,
    ) -> sqlx::Result<()> {
        let (mut tx, time) = (self.store.write().await?, now());
        for (approved, object) in &results {
            let id = &approved.approval_id;
            sending::add_result(&mut tx, id, Some(changeset_id), *object, time).await?;
            sent(&mut tx, &approved.ticket_id, time).await?;
        }
        sending::end_changeset(&mut tx, changeset_id, None, time).await?;
        tx.commit().await?;
        total.sent += results.len();
        Ok(())
    }

    /// Reads every object and applies the changes to it. Tickets that need no upload are
    /// finished here, and those that need the mapper go back.
    async fn plan(&self, ready: Vec<Approved>, total: &mut Sent) -> Result<Plan, SendError> {
        let mut plan = Plan::default();
        // The objects as they were read, with the position of their changed copy.
        let mut read = BTreeMap::<ObjectId, (Object, Option<usize>)>::new();
        for approved in ready {
            let Some(name) = approved.payload.object else {
                let placeholder = -1 - i64::try_from(plan.objects.len()).unwrap_or(0);
                let place = approved
                    .payload
                    .location
                    .unwrap_or(osm_companion_api::Location { lat: 0.0, lon: 0.0 });
                let tags = new_tags(&approved);
                let object = Object::new_node(placeholder, (place.lat, place.lon), tags);
                plan.objects.push(object);
                plan.parts.push((approved, plan.objects.len() - 1));
                continue;
            };
            let (original, copy) = match read.entry(name) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(new) => {
                    let Some(object) = self.osm.read(name).await? else {
                        self.back(&approved, None, total).await?;
                        continue;
                    };
                    new.insert((object, None))
                }
            };
            let changes = &approved.payload.changes;
            if apply(&mut original.tags.clone(), changes) == Ok(false) {
                self.already_there(&approved, original, total).await?;
                continue;
            }
            // Two photos can show the same place, so build on what the first one changed.
            let base = copy.map_or(&*original, |copy| &plan.objects[copy]);
            let mut tags = base.tags.clone();
            if apply(&mut tags, changes).is_err() {
                let original = original.clone();
                self.back(&approved, Some(&original), total).await?;
                continue;
            }
            let position = *copy.get_or_insert_with(|| {
                plan.objects.push(original.clone());
                plan.objects.len() - 1
            });
            plan.objects[position].tags = tags;
            plan.parts.push((approved, position));
        }
        Ok(plan)
    }

    async fn already_there(
        &self,
        approved: &Approved,
        object: &Object,
        total: &mut Sent,
    ) -> sqlx::Result<()> {
        let (mut tx, time) = (self.store.write().await?, now());
        let object = Uploaded {
            old_id: object.id,
            object: object.name(),
            version: object.version,
        };
        sending::add_result(&mut tx, &approved.approval_id, None, Some(object), time).await?;
        sent(&mut tx, &approved.ticket_id, time).await?;
        tx.commit().await?;
        total.sent += 1;
        Ok(())
    }

    /// Lets the mapper check a ticket again, against the object as it is now.
    async fn back(
        &self,
        approved: &Approved,
        object: Option<&Object>,
        total: &mut Sent,
    ) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        review::check_again(&mut tx, &approved.ticket_id, object, now()).await?;
        tx.commit().await?;
        total.check_again += 1;
        Ok(())
    }

    async fn upload(&self, plan: &Plan, total: &mut Sent) -> Result<Upload, SendError> {
        let id = new_id();
        let mut tx = self.store.write().await?;
        sending::add_changeset(&mut tx, &id, self.walk_id, self.comment, now()).await?;
        tx.commit().await?;
        let tags = BTreeMap::from([
            ("comment", self.comment.to_owned()),
            (
                "created_by",
                concat!("OSM Companion ", env!("CARGO_PKG_VERSION")).to_owned(),
            ),
            ("source", "survey".to_owned()),
        ]);
        let osm_id = match self.osm.create_changeset(&tags).await {
            Ok(osm_id) => osm_id,
            // At worst, an empty changeset stays behind, which closes itself.
            Err(error) => {
                self.failed(&id, &error.detail).await?;
                return Err(error.into());
            }
        };
        let approvals: Vec<_> = plan
            .parts
            .iter()
            .map(|(approved, _)| approved.approval_id.clone())
            .collect();
        let mut tx = self.store.write().await?;
        sending::start_upload(&mut tx, &id, osm_id, &approvals).await?;
        tx.commit().await?;

        let document = change_document(&plan.objects, osm_id);
        match self.osm.upload(osm_id, document).await {
            Ok(uploaded) => {
                let find = |position: usize| {
                    let object = &plan.objects[position];
                    uploaded
                        .iter()
                        .find(|done| done.old_id == object.id && done.object.kind == object.kind)
                        .copied()
                };
                let results = plan.parts.iter().map(|(a, n)| (a, find(*n))).collect();
                self.arrived(&id, results, total).await?;
                total.changeset = Some(osm_id);
                tracing::info!(
                    objects = plan.objects.len(),
                    changeset = osm_id,
                    "sent a walk"
                );
                if let Err(error) = self.osm.close(osm_id).await {
                    // It closes itself after an hour.
                    tracing::warn!(detail = error.detail, "could not close the changeset");
                }
                Ok(Upload::Arrived)
            }
            // A clear refusal: nothing was changed.
            Err(error) if error.status.is_some_and(|status| status < 500) => {
                self.failed(&id, &error.detail).await?;
                let _ = self.osm.close(osm_id).await;
                match error.status {
                    Some(404 | 409 | 410 | 412) => Ok(Upload::Outdated(error)),
                    _ => Err(error.into()),
                }
            }
            Err(error) => {
                tracing::warn!(detail = error.detail, "the answer to an upload got lost");
                let changeset = Unfinished {
                    id,
                    osm_id: Some(osm_id),
                };
                if self.look_up(&changeset, total).await? {
                    Ok(Upload::Arrived)
                } else {
                    Err(error.into())
                }
            }
        }
    }
}

fn new_tags(approved: &Approved) -> Tags {
    let changes = approved.payload.changes.iter();
    changes
        .filter_map(|change| Some((change.key.clone(), change.new.clone()?)))
        .collect()
}

async fn sent(tx: &mut crate::store::Tx, ticket_id: &str, time: i64) -> sqlx::Result<()> {
    tickets::set_state(tx, ticket_id, TicketState::Sent, time).await?;
    tickets::add_event(tx, ticket_id, Actor::User, "sent", &json!({}), time).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(key: &str, old: Option<&str>, new: Option<&str>) -> ApprovedChange {
        ApprovedChange {
            key: key.into(),
            old: old.map(str::to_owned),
            new: new.map(str::to_owned),
        }
    }

    #[test]
    fn changes_only_apply_to_what_the_mapper_saw() {
        let current = || {
            Tags::from(
                [
                    ("name", "Tea"),
                    ("phone", "1"),
                    ("check_date", "2026-12-20"),
                ]
                .map(|(k, v)| (k.to_owned(), v.to_owned())),
            )
        };
        let on = |changes: &[ApprovedChange]| {
            let mut tags = current();
            apply(&mut tags, changes).map(|changed| (changed, tags))
        };
        let new = change("name", Some("Tea"), Some("Tea & Co"));
        let gone = change("phone", Some("1"), None);
        let (changed, tags) = on(&[new.clone(), gone]).unwrap_or_default();
        assert!(changed && tags["name"] == "Tea & Co" && !tags.contains_key("phone"));
        assert_eq!(on(&[change("phone", Some("2"), Some("3"))]), Err(()));
        assert_eq!(on(&[change("name", None, Some("Coffee"))]), Err(()));
        assert_eq!(
            on(&[change("fax", Some("1"), None)]),
            Ok((false, current()))
        );
        assert_eq!(
            on(&[change("phone", None, Some("1"))]),
            Ok((false, current()))
        );
        // Dates of checks never cause a conflict.
        let date = |new| change("check_date", None, Some(new));
        assert_eq!(on(&[date("2026-12-19")]), Ok((false, current())));
        assert!(
            matches!(on(&[date("2026-12-24")]), Ok((true, tags)) if tags["check_date"] == "2026-12-24")
        );
    }
}
