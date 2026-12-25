//! Sends a place to OpenStreetMap as soon as the mapper is done with it, in a changeset of its own.
//!
//! The object is read again right before. If someone changed the same details in the meantime, the
//! ticket goes back to the mapper. An upload whose answer got lost is looked up before anything
//! else is sent for that ticket, so nothing is sent twice.

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use osm_companion_api::{Tags, TicketState, kinds};
use serde_json::json;
use tokio::{sync::Notify, time::sleep};

use crate::{
    app::{new_id, now},
    osm::{Object, Osm, Uploaded, change_document},
    remote::{RemoteError, Retry},
    review,
    store::{
        Store, Tx,
        sending::{self, Approved, ApprovedChange, Unfinished},
        tickets::{self, Actor},
    },
};

/// How often to start over because someone else was faster.
const ATTEMPTS: usize = 3;
/// OpenStreetMap accepts no longer comment.
const LONGEST: usize = 255;
/// How often to look whether an account is connected now.
pub const LOOK: Duration = Duration::from_secs(5);
/// How long to wait after the first failure.
pub const PAUSE: Duration = Duration::from_secs(15);
const LONGEST_PAUSE: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    /// The upload may or may not have arrived. The next attempt starts by finding out.
    #[error("nobody knows whether the upload arrived")]
    Uncertain(RemoteError),
    #[error("it was not accepted")]
    Remote(RemoteError),
    #[error("database error")]
    Database(#[from] sqlx::Error),
}

impl From<RemoteError> for SendError {
    fn from(error: RemoteError) -> Self {
        Self::Remote(error)
    }
}

impl SendError {
    /// Stored with the ticket, and explained to the mapper by the API.
    fn code(&self) -> &'static str {
        match self {
            Self::Uncertain(_) => "uncertain",
            Self::Remote(error) => error.code,
            Self::Database(_) => "internal",
        }
    }

    fn detail(&self) -> String {
        match self {
            Self::Uncertain(error) | Self::Remote(error) => error.detail.clone(),
            Self::Database(error) => error.to_string(),
        }
    }

    /// Whether the same upload would be refused again, while others may be fine.
    fn is_final(&self) -> bool {
        matches!(self, Self::Remote(error) if error.retry == Retry::Never)
    }

    fn wait(&self) -> Option<Duration> {
        match self {
            Self::Uncertain(error) | Self::Remote(error) => match error.retry {
                Retry::Later(wait) => wait,
                _ => None,
            },
            Self::Database(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It is on the map.
    Sent,
    /// The mapper has to look at it again, because the map changed.
    CheckAgain,
    /// There is nothing to send, for example because the mapper took it back.
    Nothing,
}

/// Sends whatever is done, one place after the other.
pub struct Courier {
    pub store: Arc<Store>,
    pub site: String,
    /// Signalled when the mapper is done with a place.
    pub wake: Arc<Notify>,
    pub look: Duration,
    pub pause: Duration,
}

impl Courier {
    /// Runs until it is dropped. Dropping it in the middle is safe.
    pub async fn run(self) {
        // Approvals that OpenStreetMap does not accept. They are tried again after a restart.
        let mut refused = HashSet::new();
        let mut pause = self.pause;
        loop {
            // The account can be connected at any time, by another process.
            let osm = match Osm::open(Some(&self.site), self.store.dir()) {
                Ok(Some(osm)) => osm,
                Ok(None) => {
                    sleep(self.look).await;
                    continue;
                }
                Err(error) => {
                    tracing::error!(%error, "cannot send anything");
                    return;
                }
            };
            let wait = match self.send_all(&osm, &mut refused).await {
                Ok(()) => {
                    pause = self.pause;
                    LONGEST_PAUSE
                }
                Err(error) => {
                    let wait = pause.max(error.wait().unwrap_or_default());
                    pause = (pause * 2).min(LONGEST_PAUSE);
                    wait
                }
            };
            tokio::select! {
                () = self.wake.notified() => {}
                () = sleep(wait) => {}
            }
        }
    }

    /// Stops at the first problem that the other places would have as well.
    async fn send_all(&self, osm: &Osm, refused: &mut HashSet<String>) -> Result<(), SendError> {
        let waiting = {
            let mut tx = self.store.read().await?;
            sending::waiting(&mut tx).await?
        };
        let mut left = waiting
            .into_iter()
            .filter(|(_, approval_id)| !refused.contains(approval_id))
            .collect::<VecDeque<_>>();
        while let Some((ticket_id, approval_id)) = left.pop_front() {
            let Err(error) = send(&self.store, osm, &ticket_id).await else {
                continue;
            };
            tracing::warn!(
                ticket = ticket_id,
                code = error.code(),
                detail = error.detail(),
                "a place was not sent"
            );
            let mut tx = self.store.write().await?;
            tickets::set_send_problem(&mut tx, &ticket_id, Some(error.code())).await?;
            if error.is_final() {
                tx.commit().await?;
                refused.insert(approval_id);
                continue;
            }
            let code = match error {
                SendError::Uncertain(_) => "unavailable",
                _ => error.code(),
            };
            for (ticket_id, _) in &left {
                tickets::set_send_problem(&mut tx, ticket_id, Some(code)).await?;
            }
            tx.commit().await?;
            return Err(error);
        }
        Ok(())
    }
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

/// What other mappers read about a change. `tags` are those of the object afterwards.
fn comment(approved: &Approved, tags: &Tags) -> String {
    let name = tags
        .get("name")
        .cloned()
        .or_else(|| kinds::place_label(tags))
        .unwrap_or_else(|| "a place".into());
    let mut details: Vec<&str> = Vec::new();
    for change in &approved.payload.changes {
        let what = match change.key.as_str() {
            key if key.starts_with("check_date") => continue,
            key if kinds::KEYS.contains(&key) => "type",
            "opening_hours" => "opening hours",
            "phone" | "contact:phone" => "phone number",
            "website" | "contact:website" => "website",
            "email" | "contact:email" => "email address",
            "name" => "name",
            _ => "details",
        };
        if !details.contains(&what) {
            details.push(what);
        }
    }
    let words = match details.split_last() {
        _ if approved.payload.object.is_none() => format!("Add {name}, as on its sign"),
        None => format!("Confirm that {name} is still there"),
        Some((last, [])) => format!("Update the {last} of {name}, as on its sign"),
        Some((last, others)) => {
            let others = others.join(", ");
            format!("Update the {others} and {last} of {name}, as on its sign")
        }
    };
    words.chars().take(LONGEST).collect()
}

/// Sends one ticket, if it is ready.
pub async fn send(store: &Store, osm: &Osm, ticket_id: &str) -> Result<Outcome, SendError> {
    let sender = Sender {
        store,
        osm,
        ticket_id,
    };
    let (approved, before) = {
        let mut tx = store.read().await?;
        (
            sending::ready(&mut tx, ticket_id).await?,
            sending::unfinished(&mut tx, ticket_id).await?,
        )
    };
    let Some(approved) = approved else {
        return Ok(Outcome::Nothing);
    };
    if let Some(before) = before
        && sender.look_up(&before, &approved).await?
    {
        return Ok(Outcome::Sent);
    }
    for _ in 0..ATTEMPTS {
        if let Some(outcome) = sender.send(&approved).await? {
            return Ok(outcome);
        }
    }
    Err(RemoteError::unavailable("others change the same place all the time").into())
}

struct Sender<'a> {
    store: &'a Store,
    osm: &'a Osm,
    ticket_id: &'a str,
}

impl Sender<'_> {
    /// Reads the object, applies the changes and uploads it. None if someone else changed it right
    /// before, so that it has to be read again.
    async fn send(&self, approved: &Approved) -> Result<Option<Outcome>, SendError> {
        let payload = &approved.payload;
        let object = match payload.object {
            None => {
                let Some(place) = payload.location else {
                    return Ok(Some(self.back(approved, None).await?));
                };
                Object::new_node(-1, (place.lat, place.lon), new_tags(approved))
            }
            Some(name) => {
                let Some(mut object) = self.osm.read(name).await? else {
                    return Ok(Some(self.back(approved, None).await?));
                };
                let mut tags = object.tags.clone();
                match apply(&mut tags, &payload.changes) {
                    Ok(true) => object.tags = tags,
                    Ok(false) => return Ok(Some(self.already_there(approved, &object).await?)),
                    Err(()) => return Ok(Some(self.back(approved, Some(&object)).await?)),
                }
                object
            }
        };
        self.upload(approved, object).await
    }

    /// Whether the mapper still wants to send this.
    async fn is_wanted(&self, tx: &mut Tx, approved: &Approved) -> sqlx::Result<bool> {
        let ready = sending::ready(tx, self.ticket_id).await?;
        Ok(ready.is_some_and(|ready| ready.approval_id == approved.approval_id))
    }

    /// Finds out what became of an upload. Returns whether it has arrived.
    async fn look_up(
        &self,
        changeset: &Unfinished,
        approved: &Approved,
    ) -> Result<bool, SendError> {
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
        let found = contents
            .iter()
            .find(|object| match approved.payload.object {
                Some(name) => object.name() == name,
                None => object.version == 1 && object.tags == new_tags(approved),
            });
        let found = found.map(|object| Uploaded {
            old_id: object.id,
            object: object.name(),
            version: object.version,
        });
        self.arrived(approved, &changeset.id, found).await?;
        Ok(true)
    }

    async fn failed(&self, changeset_id: &str, why: &str) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        sending::end_changeset(&mut tx, changeset_id, Some(why), now()).await?;
        tx.commit().await
    }

    /// Records that it is on the map. Without a changeset, it was there already.
    async fn record(
        &self,
        tx: &mut Tx,
        approved: &Approved,
        changeset_id: Option<&str>,
        object: Option<Uploaded>,
    ) -> sqlx::Result<()> {
        let (id, time) = (self.ticket_id, now());
        sending::add_result(tx, &approved.approval_id, changeset_id, object, time).await?;
        if let Some(id) = changeset_id {
            sending::end_changeset(tx, id, None, time).await?;
        }
        tickets::set_send_problem(tx, id, None).await?;
        tickets::set_state(tx, id, TicketState::Sent, time).await?;
        tickets::add_event(tx, id, Actor::Worker, "sent", &json!({}), time).await
    }

    async fn arrived(
        &self,
        approved: &Approved,
        changeset_id: &str,
        object: Option<Uploaded>,
    ) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        self.record(&mut tx, approved, Some(changeset_id), object)
            .await?;
        tx.commit().await
    }

    async fn already_there(&self, approved: &Approved, object: &Object) -> sqlx::Result<Outcome> {
        let mut tx = self.store.write().await?;
        if !self.is_wanted(&mut tx, approved).await? {
            return Ok(Outcome::Nothing);
        }
        let object = Uploaded {
            old_id: object.id,
            object: object.name(),
            version: object.version,
        };
        self.record(&mut tx, approved, None, Some(object)).await?;
        tx.commit().await?;
        Ok(Outcome::Sent)
    }

    /// Lets the mapper check a ticket again, against the object as it is now.
    async fn back(&self, approved: &Approved, object: Option<&Object>) -> sqlx::Result<Outcome> {
        let mut tx = self.store.write().await?;
        if !self.is_wanted(&mut tx, approved).await? {
            return Ok(Outcome::Nothing);
        }
        review::check_again(&mut tx, self.ticket_id, object, now()).await?;
        tx.commit().await?;
        Ok(Outcome::CheckAgain)
    }

    /// None if the object is newer than the one that was read. Then nothing was changed.
    async fn upload(
        &self,
        approved: &Approved,
        object: Object,
    ) -> Result<Option<Outcome>, SendError> {
        let id = new_id();
        let comment = comment(approved, &object.tags);
        let mut tx = self.store.write().await?;
        // From here on, it cannot be taken back.
        if !self.is_wanted(&mut tx, approved).await? {
            return Ok(Some(Outcome::Nothing));
        }
        sending::add_changeset(&mut tx, &id, approved, &comment, now()).await?;
        tx.commit().await?;
        let tags = BTreeMap::from([
            ("comment", comment),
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
        let mut tx = self.store.write().await?;
        sending::start_upload(&mut tx, &id, osm_id).await?;
        tx.commit().await?;

        let objects = [object];
        match self
            .osm
            .upload(osm_id, change_document(&objects, osm_id))
            .await
        {
            Ok(uploaded) => {
                let [object] = &objects;
                let done = uploaded
                    .into_iter()
                    .find(|done| done.old_id == object.id && done.object.kind == object.kind);
                self.arrived(approved, &id, done).await?;
                tracing::info!(changeset = osm_id, "sent a place");
                if let Err(error) = self.osm.close(osm_id).await {
                    // It closes itself after an hour.
                    tracing::warn!(detail = error.detail, "could not close the changeset");
                }
                Ok(Some(Outcome::Sent))
            }
            // A clear refusal: nothing was changed.
            Err(error) if error.status.is_some_and(|status| status < 500) => {
                self.failed(&id, &error.detail).await?;
                let _ = self.osm.close(osm_id).await;
                match error.status {
                    Some(404 | 409 | 410 | 412) => Ok(None),
                    _ => Err(error.into()),
                }
            }
            Err(error) => {
                tracing::warn!(detail = error.detail, "the answer to an upload got lost");
                let changeset = Unfinished {
                    id,
                    osm_id: Some(osm_id),
                };
                if self.look_up(&changeset, approved).await? {
                    Ok(Some(Outcome::Sent))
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::store::sending::Payload;

    fn change(key: &str, old: Option<&str>, new: Option<&str>) -> ApprovedChange {
        ApprovedChange {
            key: key.into(),
            old: old.map(str::to_owned),
            new: new.map(str::to_owned),
        }
    }

    #[test]
    fn a_comment_says_what_changed() {
        let words = |is_new: bool, changes: Vec<ApprovedChange>| {
            let approved = Approved {
                approval_id: String::new(),
                ticket_id: String::new(),
                walk_id: String::new(),
                payload: Payload {
                    format: 1,
                    object: (!is_new).then(|| "node/1".parse().unwrap()),
                    version: None,
                    location: None,
                    changes,
                },
            };
            comment(&approved, &Tags::from([("name".into(), "Tea".into())]))
        };
        let date = || change("check_date", None, Some("2026-12-24"));
        let hours = || change("opening_hours", None, Some("24/7"));
        let phone = || change("contact:phone", None, Some("1"));
        let kind = || change("shop", None, Some("tea"));
        for (is_new, changes, expected) in [
            (true, vec![kind(), hours()], "Add Tea, as on its sign"),
            (false, vec![date()], "Confirm that Tea is still there"),
            (
                false,
                vec![hours(), date()],
                "Update the opening hours of Tea, as on its sign",
            ),
            (
                false,
                vec![kind(), hours(), phone()],
                "Update the type, opening hours and phone number of Tea, as on its sign",
            ),
        ] {
            assert_eq!(words(is_new, changes), expected);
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
