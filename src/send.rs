//! Sends a place to OpenStreetMap as soon as the mapper is done with it, in a changeset of its own.
//!
//! The object is read again right before. If someone changed the same details in the meantime, the
//! ticket goes back to the mapper. An upload whose answer got lost is looked up before anything
//! else is sent for that ticket, so nothing is sent twice. A new place is also looked for among what
//! this app sent before, in case that our database does not know everything.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};

use pinhole_api::{Tags, TicketState, kinds};
use pinhole_core::record::CHANGED;
use serde_json::json;
use tokio::{sync::Notify, time::sleep};

use crate::{
    accounts::Accounts,
    app::{new_id, now},
    osm::{Object, Osm, Uploaded, change_document, history::Changeset},
    places::{Point, distance},
    remote::{RemoteError, Retry},
    store::{
        Store, Tx, edits, places,
        sending::{self, Approved, ApprovedChange, Unfinished},
        tickets::{self, Actor},
        users,
    },
};

/// How often to start over because someone else was faster.
const ATTEMPTS: usize = 3;
/// The place cannot be deleted, because it is a corner of something else.
const IN_USE: &str = "in_use";
/// OpenStreetMap does not accept the edit.
const REJECTED: &str = "rejected";
/// How far apart one place can be from itself, in metres, because OpenStreetMap rounds positions.
const SAME: f64 = 0.5;
/// OpenStreetMap accepts no longer comment.
const LONGEST: usize = 255;
/// What this app calls itself on the map, and what it was called before.
const NAMES: [&str; 2] = ["Pinhole", "OSM Companion"];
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
    /// There is nothing to send.
    Nothing,
}

/// Sends whatever is done, one place after the other, each in the name of its owner.
pub struct Courier {
    pub store: Arc<Store>,
    pub accounts: Arc<Accounts>,
    pub site: String,
    /// Signalled when a mapper is done with a place, or signed in again.
    pub wake: Arc<Notify>,
    pub pause: Duration,
}

impl Courier {
    /// Runs until it is dropped. Dropping it in the middle is safe.
    pub async fn run(self) {
        let mut pause = self.pause;
        loop {
            let wait = match self.send_all().await {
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

    /// Goes on with the next user if one has trouble, and returns the last trouble.
    async fn send_all(&self) -> Result<(), SendError> {
        let waiting = {
            let mut tx = self.store.read().await?;
            sending::waiting(&mut tx).await?
        };
        let mut users: Vec<(String, VecDeque<String>)> = Vec::new();
        for (user_id, ticket_id) in waiting {
            match users.iter_mut().find(|(known, _)| *known == user_id) {
                Some((_, tickets)) => tickets.push_back(ticket_id),
                None => users.push((user_id, VecDeque::from([ticket_id]))),
            }
        }
        let mut result = Ok(());
        for (user_id, tickets) in users {
            if let Err(error) = self.send_of(&user_id, tickets).await {
                result = Err(error);
            }
        }
        result
    }

    /// Stops at the first problem that the user's other places would have as well.
    async fn send_of(&self, user_id: &str, mut left: VecDeque<String>) -> Result<(), SendError> {
        let Some((token, sealed)) = self.accounts.token(user_id).await? else {
            return Ok(());
        };
        let osm = Osm::new(&self.site, &token).map_err(RemoteError::unavailable)?;
        while let Some(ticket_id) = left.pop_front() {
            let Err(error) = send(&self.store, &osm, &ticket_id).await else {
                continue;
            };
            tracing::warn!(
                ticket = ticket_id,
                code = error.code(),
                detail = error.detail(),
                "a place was not sent"
            );
            let mut tx = self.store.write().await?;
            if error.is_final() {
                // It would wait forever, and nothing of it is on the map.
                come_back(&mut tx, &ticket_id, REJECTED, None).await?;
                tx.commit().await?;
                continue;
            }
            tickets::set_send_problem(&mut tx, &ticket_id, Some(error.code())).await?;
            let code = match error {
                SendError::Uncertain(_) => "unavailable",
                _ => error.code(),
            };
            for ticket_id in &left {
                tickets::set_send_problem(&mut tx, ticket_id, Some(code)).await?;
            }
            tx.commit().await?;
            if error.code() == "not_allowed" {
                // Only the mapper can change that, by signing in again.
                self.accounts.refused(user_id, &sealed).await?;
                return Ok(());
            }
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
    let old = approved.payload.replaces.as_ref().map(|old| &old.tags);
    let old_name = old.map(|tags| {
        tags.get("name")
            .cloned()
            .or_else(|| kinds::place_label(tags))
    });
    let words = match details.split_last() {
        _ if old_name.is_some() => {
            let old = old_name.flatten().unwrap_or_else(|| "a place".into());
            format!("Replace {old} with {name}, as on its sign")
        }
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

/// Whether an app that calls itself this is this one, in any version.
pub fn is_ours(made_with: &str) -> bool {
    let name = made_with
        .rsplit_once(' ')
        .map_or(made_with, |(name, _)| name);
    NAMES.contains(&name)
}

/// Ends an approval, because `why`. Its phone hears of it, and makes a new edit. Until then, everything
/// about the ticket stays as it is.
async fn come_back(
    tx: &mut Tx,
    ticket_id: &str,
    why: &'static str,
    object: Option<&Object>,
) -> sqlx::Result<()> {
    let time = now();
    let element = match object {
        Some(object) => Some(object.element(position(tx, ticket_id).await?)),
        None => None,
    };
    sending::end(tx, ticket_id, Some(why), element.as_ref(), time).await?;
    edits::withdraw(tx, ticket_id, time).await?;
    tickets::set_send_problem(tx, ticket_id, Some(why)).await?;
    tickets::set_state(tx, ticket_id, TicketState::NeedsReview, time).await?;
    let detail = json!({ "why": why });
    tickets::add_event(tx, ticket_id, Actor::Worker, "came_back", &detail, time).await
}

/// Where the mapper saw the place. OpenStreetMap does not say where an outline is.
async fn position(tx: &mut Tx, ticket_id: &str) -> sqlx::Result<Point> {
    let snapshot = places::snapshot_of_ticket(tx, ticket_id).await?;
    if let Some(position) = snapshot.and_then(|snapshot| snapshot.location) {
        return Ok(position);
    }
    let ticket = tickets::get(tx, ticket_id).await?;
    Ok(ticket
        .and_then(|ticket| ticket.location)
        .unwrap_or_default())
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
    // Only something new can be on the map twice. OpenStreetMap checks the version of the rest.
    if approved.payload.object.is_none() && sender.was_sent_before(&approved).await? {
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
        let mut old = None;
        let object = match payload.object {
            None => {
                let Some(place) = payload.location else {
                    return Ok(Some(self.back(None, CHANGED).await?));
                };
                if let Some(replaces) = &payload.replaces {
                    let found = self.osm.read(replaces.object).await?;
                    // Someone else may have updated or replaced it already.
                    if found.as_ref().map(|found| &found.tags) != Some(&replaces.tags) {
                        return Ok(Some(self.back(found.as_ref(), CHANGED).await?));
                    }
                    old = found;
                }
                Object::new_node(-1, (place.lat, place.lon), new_tags(approved))
            }
            Some(name) => {
                let Some(mut object) = self.osm.read(name).await? else {
                    return Ok(Some(self.back(None, CHANGED).await?));
                };
                let mut tags = object.tags.clone();
                match apply(&mut tags, &payload.changes) {
                    Ok(true) => object.tags = tags,
                    Ok(false) => return Ok(Some(self.already_there(approved, &object).await?)),
                    Err(()) => {
                        return Ok(Some(self.back(Some(&object), CHANGED).await?));
                    }
                }
                object
            }
        };
        self.upload(approved, object, old).await
    }

    /// Finds out what became of an upload. Returns whether it has arrived.
    async fn look_up(
        &self,
        changeset: &Unfinished,
        approved: &Approved,
    ) -> Result<bool, SendError> {
        let contents = match changeset.osm_id {
            Some(osm_id) => {
                let contents = self.close_and_read(osm_id).await;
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
                None => is_new_place(object, approved),
            });
        self.arrived(approved, Some(&changeset.id), found.cloned())
            .await?;
        Ok(true)
    }

    async fn close_and_read(&self, osm_id: i64) -> Result<Vec<Object>, RemoteError> {
        // After closing it, an upload that is still on its way cannot arrive any more.
        self.osm.close(osm_id).await?;
        let changeset = self.osm.history.changeset(osm_id).await?;
        let changeset = changeset.ok_or_else(|| RemoteError::unavailable("no such changeset"))?;
        self.contents(&changeset).await
    }

    /// Everything in a closed changeset. An error if that is not certain.
    async fn contents(&self, changeset: &Changeset) -> Result<Vec<Object>, RemoteError> {
        if changeset.open {
            return Err(RemoteError::unavailable("the changeset is still open"));
        }
        if changeset.changes_count == 0 {
            return Ok(Vec::new());
        }
        // OpenStreetMap reads downloads from a copy of its database, which can be a little behind.
        let changes = self.osm.history.changes(changeset.id).await?;
        if changes.is_empty() {
            return Err(RemoteError::unavailable("the changes are not visible yet"));
        }
        Ok(changes.into_iter().map(|changed| changed.object).collect())
    }

    /// Looks for a new place among what this app has sent for the mapper without our database
    /// knowing, because the service crashed or started with an older copy of it. Records what it
    /// finds as if the answer had just arrived.
    async fn was_sent_before(&self, approved: &Approved) -> Result<bool, SendError> {
        let user = users::osm_id_of_ticket(&mut *self.store.read().await?, self.ticket_id).await?;
        let (Some(user), Some(place)) = (user, approved.payload.location) else {
            return Ok(false);
        };
        let history = &self.osm.history;
        // What is still on its way cannot be found yet, so it must not arrive afterwards.
        for changeset in self.unknown(history.open(user).await).await? {
            self.osm.close(changeset.id).await?;
        }
        let there = history.at(user, (place.lat, place.lon)).await;
        for changeset in self.unknown(there).await? {
            let contents = self.contents(&changeset).await.map_err(unread)?;
            let found = contents
                .into_iter()
                .find(|object| is_new_place(object, approved));
            let Some(object) = found else {
                continue;
            };
            tracing::warn!(
                changeset = changeset.id,
                "a place was on the map already, without a trace in the database"
            );
            let (id, comment) = (new_id(), comment(approved, &object.tags));
            let mut tx = self.store.write().await?;
            sending::add_changeset(&mut tx, &id, approved, &comment, now()).await?;
            sending::start_upload(&mut tx, &id, changeset.id).await?;
            tx.commit().await?;
            self.arrived(approved, Some(&id), Some(object)).await?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Those of someone's changesets that this app made, but that our database does not know.
    async fn unknown(
        &self,
        changesets: Result<Vec<Changeset>, RemoteError>,
    ) -> Result<Vec<Changeset>, SendError> {
        let mut unknown = Vec::new();
        let mut tx = self.store.read().await?;
        for changeset in changesets.map_err(unread)? {
            let made_with = changeset.tags.get("created_by");
            if made_with.is_some_and(|name| is_ours(name))
                && !sending::is_known(&mut tx, changeset.id).await?
            {
                unknown.push(changeset);
            }
        }
        Ok(unknown)
    }

    async fn failed(&self, changeset_id: &str, why: &str) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        sending::end_changeset(&mut tx, changeset_id, Some(why), now()).await?;
        tx.commit().await
    }

    /// Records that it is on the map, as `object`. Without a changeset, it was there already.
    async fn arrived(
        &self,
        approved: &Approved,
        changeset_id: Option<&str>,
        object: Option<Object>,
    ) -> sqlx::Result<()> {
        let (mut tx, time) = (self.store.write().await?, now());
        let done = object.as_ref().map(|object| Uploaded {
            old_id: object.id,
            object: object.name(),
            version: object.version,
        });
        sending::add_result(&mut tx, &approved.approval_id, changeset_id, done, time).await?;
        let position = position(&mut tx, self.ticket_id).await?;
        let element = object.map(|object| object.element(position));
        sending::end(&mut tx, self.ticket_id, None, element.as_ref(), time).await?;
        if let Some(id) = changeset_id {
            sending::end_changeset(&mut tx, id, None, time).await?;
        }
        let id = self.ticket_id;
        tickets::set_send_problem(&mut tx, id, None).await?;
        tickets::set_state(&mut tx, id, TicketState::Sent, time).await?;
        tickets::add_event(&mut tx, id, Actor::Worker, "sent", &json!({}), time).await?;
        tx.commit().await
    }

    async fn already_there(&self, approved: &Approved, object: &Object) -> sqlx::Result<Outcome> {
        self.arrived(approved, None, Some(object.clone())).await?;
        Ok(Outcome::Sent)
    }

    /// Lets the mapper check a ticket again, against the object as it is now.
    async fn back(&self, object: Option<&Object>, why: &'static str) -> sqlx::Result<Outcome> {
        let mut tx = self.store.write().await?;
        come_back(&mut tx, self.ticket_id, why, object).await?;
        tx.commit().await?;
        Ok(Outcome::CheckAgain)
    }

    /// Uploads an object, and deletes the one that it replaces. None if one of them is newer than
    /// what was read. Then nothing was changed.
    async fn upload(
        &self,
        approved: &Approved,
        object: Object,
        old: Option<Object>,
    ) -> Result<Option<Outcome>, SendError> {
        let id = new_id();
        let comment = comment(approved, &object.tags);
        let mut tx = self.store.write().await?;
        sending::add_changeset(&mut tx, &id, approved, &comment, now()).await?;
        tx.commit().await?;
        let tags = BTreeMap::from([
            ("comment", comment),
            ("created_by", format!("{} {}", NAMES[0], crate::VERSION)),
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
            .upload(osm_id, change_document(&objects, old.as_slice(), osm_id))
            .await
        {
            Ok(uploaded) => {
                let [object] = objects;
                let done = uploaded
                    .into_iter()
                    .find(|done| done.old_id == object.id && done.object.kind == object.kind);
                let done = done.map(|done| Object {
                    id: done.object.id,
                    version: done.version,
                    ..object
                });
                self.arrived(approved, Some(&id), done).await?;
                tracing::info!(changeset = osm_id, "sent a place");
                self.close(osm_id).await;
                Ok(Some(Outcome::Sent))
            }
            // A clear refusal: nothing was changed.
            Err(error) if error.status.is_some_and(|status| status < 500) => {
                self.failed(&id, &error.detail).await?;
                self.close(osm_id).await;
                match error.status {
                    Some(412) if old.is_some() => Ok(Some(self.back(None, IN_USE).await?)),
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

    async fn close(&self, osm_id: i64) {
        if let Err(error) = self.osm.close(osm_id).await {
            // It closes itself after an hour.
            tracing::warn!(detail = error.detail, "could not close the changeset");
        }
    }
}

/// Everyone may read what was sent before. So if that does not work, it is neither the place nor its
/// mapper that OpenStreetMap refuses, and the next attempt may work.
fn unread(error: RemoteError) -> SendError {
    let wait = match error.retry {
        Retry::Later(wait) => wait,
        _ => None,
    };
    SendError::Remote(RemoteError {
        retry: Retry::Later(wait),
        ..RemoteError::unavailable(error.detail)
    })
}

/// Whether an uploaded object is the new place that the mapper approved.
fn is_new_place(object: &Object, approved: &Approved) -> bool {
    let position = object.lat.zip(object.lon).zip(approved.payload.location);
    object.version == 1
        && object.tags == new_tags(approved)
        && position.is_some_and(|(there, wanted)| distance(there, (wanted.lat, wanted.lon)) < SAME)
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
                    replaces: None,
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
    fn edits_of_this_app_are_known_by_its_names() {
        for ours in ["Pinhole 0.1.60", "Pinhole", "OSM Companion 0.1.0"] {
            assert!(is_ours(ours), "{ours}");
        }
        for other in ["iD 2.43.1", "Pinhole Camera 2", "StreetComplete 62.0", ""] {
            assert!(!is_ours(other), "{other}");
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
