//! Sends a finished edit to OpenStreetMap, in a changeset of its own, and exactly once. See docs/publishing.md.
//!
//! The object is read again right before. If someone changed the same details in the meantime, it goes back to
//! the mapper. An upload whose answer got lost is looked up before anything else is sent for that edit. A new
//! place is also looked for among what this app sent before, in case that the journal does not know everything.

use std::{collections::BTreeMap, future::Future, time::Duration};

use crate::data::{Tags, kinds};

use crate::{
    edit::{ApprovedChange, Payload},
    osm::{Object, Osm, change_document, history::Changeset},
    places::distance,
    record::CHANGED,
    remote::{RemoteError, Retry, Web},
};

/// How often to start over because someone else was faster.
const ATTEMPTS: usize = 3;
/// The place cannot be deleted, because it is a corner of something else.
pub const IN_USE: &str = "in_use";
/// OpenStreetMap does not accept the edit.
pub const REJECTED: &str = "rejected";
/// How far apart one place can be from itself, in metres, because OpenStreetMap rounds positions.
const SAME: f64 = 0.5;
/// OpenStreetMap accepts no longer comment.
const LONGEST: usize = 255;
/// What this app calls itself on the map, and what it was called before.
const NAMES: [&str; 2] = ["Pinhole", "OSM Companion"];

/// How this app signs its edits.
pub fn signature(version: &str) -> String {
    format!("{} {version}", NAMES[0])
}

/// It could not be written down.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cannot save: {0}")]
pub struct Unsaved(pub String);

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    /// The upload may or may not have arrived. The next attempt starts by finding out.
    #[error("nobody knows whether the upload arrived")]
    Uncertain(RemoteError),
    #[error("it was not accepted")]
    Remote(RemoteError),
    #[error(transparent)]
    Unsaved(#[from] Unsaved),
}

impl From<RemoteError> for SendError {
    fn from(error: RemoteError) -> Self {
        Self::Remote(error)
    }
}

fn wait_of(error: &RemoteError) -> Option<Duration> {
    match error.retry {
        Retry::Later(wait) => wait,
        _ => None,
    }
}

impl SendError {
    /// Stored with the ticket, and explained to the mapper.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Uncertain(_) => "uncertain",
            Self::Remote(error) => error.code,
            Self::Unsaved(_) => "internal",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::Uncertain(error) | Self::Remote(error) => error.detail.clone(),
            Self::Unsaved(error) => error.to_string(),
        }
    }

    fn remote(&self) -> Option<&RemoteError> {
        match self {
            Self::Uncertain(error) | Self::Remote(error) => Some(error),
            Self::Unsaved(_) => None,
        }
    }

    /// What OpenStreetMap answered, if it did.
    pub fn status(&self) -> Option<u16> {
        self.remote()?.status
    }

    /// Whether the same upload would be refused again, while others may be fine. Nothing of it is on the map.
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Remote(error) if error.retry == Retry::Never)
    }

    /// How long OpenStreetMap wants to be left alone.
    pub fn wait(&self) -> Option<Duration> {
        wait_of(self.remote()?)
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

type Saved<T> = Result<T, Unsaved>;

/// Where it is written down how an edit gets on. What a function here has returned for must last, even if the
/// battery runs out right afterwards. Everything rests on [`Journal::goes_into`].
pub trait Journal: Sync {
    /// Stands for one changeset of ours.
    type Upload: Clone + Send + Sync;

    /// A changeset is about to be opened. Nothing is uploaded yet.
    fn begin(&self, comment: &str) -> impl Future<Output = Saved<Self::Upload>> + Send;

    /// The upload goes into this one of OpenStreetMap's changesets, right after this. From now on, it may be there.
    fn goes_into(
        &self,
        upload: &Self::Upload,
        changeset: i64,
    ) -> impl Future<Output = Saved<()>> + Send;

    /// Nothing of the upload is on the map, and nothing of it can arrive any more.
    fn failed(&self, upload: &Self::Upload, why: &str) -> impl Future<Output = Saved<()>> + Send;

    /// It is on the map, as `object` if that is known. Without an upload, it was there already.
    fn arrived(
        &self,
        upload: Option<&Self::Upload>,
        object: Option<&Object>,
    ) -> impl Future<Output = Saved<()>> + Send;

    /// The mapper has to check it again, against the object as it is now.
    fn back(
        &self,
        object: Option<&Object>,
        why: &'static str,
    ) -> impl Future<Output = Saved<()>> + Send;

    /// Whether one of OpenStreetMap's changesets is written down here, for whatever edit.
    fn knows(&self, changeset: i64) -> impl Future<Output = Saved<bool>> + Send;
}

/// An upload whose end was never written down, because of a crash or a lost connection.
#[derive(Debug, Clone)]
pub struct Unfinished<Upload> {
    pub upload: Upload,
    /// None if nothing can have been uploaded.
    pub changeset: Option<i64>,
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
        if !change.manual_date && change.key.starts_with("check_date") && change.new.is_some() {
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
fn comment(payload: &Payload, tags: &Tags) -> String {
    if payload.removes {
        let gone = old_tags(payload);
        let name = gone.get("name").cloned();
        let name = name.or_else(|| kinds::place_label(&gone));
        let name = name.unwrap_or_else(|| "a place".into());
        let words = format!("Remove {name}, which is not there any more");
        return words.chars().take(LONGEST).collect();
    }
    let name = tags
        .get("name")
        .cloned()
        .or_else(|| kinds::place_label(tags))
        .unwrap_or_else(|| "a place".into());
    let mut details: Vec<&str> = Vec::new();
    for change in &payload.changes {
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
    let old = payload.replaces.as_ref().map(|old| &old.tags);
    let old_name = old.map(|tags| {
        tags.get("name")
            .cloned()
            .or_else(|| kinds::place_label(tags))
    });
    let suffix = if payload.from_map {
        ""
    } else {
        ", as on its sign"
    };
    let words = match details.split_last() {
        None if payload.from_map => format!("Update {name}"),
        _ if old_name.is_some() => {
            let old = old_name.flatten().unwrap_or_else(|| "a place".into());
            format!("Replace {old} with {name}, as on its sign")
        }
        _ if payload.object.is_none() => format!("Add {name}, as on its sign"),
        None => format!("Confirm that {name} is still there"),
        Some((last, [])) => format!("Update the {last} of {name}{suffix}"),
        Some((last, others)) => {
            let others = others.join(", ");
            format!("Update the {others} and {last} of {name}{suffix}")
        }
    };
    words.chars().take(LONGEST).collect()
}

/// What the map said about everything that changes, as the mapper saw it.
fn old_tags(payload: &Payload) -> Tags {
    let changes = payload.changes.iter();
    changes
        .filter_map(|change| Some((change.key.clone(), change.old.clone()?)))
        .collect()
}

/// Whether an app that calls itself this is this one, in any version.
pub fn is_ours(made_with: &str) -> bool {
    let name = made_with
        .rsplit_once(' ')
        .map_or(made_with, |(name, _)| name);
    NAMES.contains(&name)
}

/// Sends one edit in the name of a mapper.
pub struct Sender<'a, W, J: Journal> {
    pub osm: &'a Osm<W>,
    pub journal: &'a J,
    pub payload: &'a Payload,
    /// The mapper's number on OpenStreetMap.
    pub mapper: i64,
    /// See [`signature`].
    pub made_with: &'a str,
}

impl<W: Web, J: Journal> Sender<'_, W, J> {
    /// `before` is this edit's last upload, if nobody knows yet how it ended.
    pub async fn send(&self, before: Option<&Unfinished<J::Upload>>) -> Result<Outcome, SendError> {
        if let Some(before) = before
            && self.look_up(before).await?
        {
            return Ok(Outcome::Sent);
        }
        // Only something new can be on the map twice. OpenStreetMap checks the version of the rest.
        if self.payload.object.is_none() && self.was_sent_before().await? {
            return Ok(Outcome::Sent);
        }
        for _ in 0..ATTEMPTS {
            if let Some(outcome) = self.try_once().await? {
                return Ok(outcome);
            }
        }
        Err(RemoteError::unavailable("others change the same place all the time").into())
    }

    /// Reads the object, applies the changes and uploads it. None if someone else changed it right
    /// before, so that it has to be read again.
    async fn try_once(&self) -> Result<Option<Outcome>, SendError> {
        let payload = self.payload;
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
                Object::new_node(-1, (place.lat, place.lon), new_tags(payload))
            }
            Some(name) => {
                let Some(mut object) = self.osm.read(name).await? else {
                    if payload.removes {
                        // Someone else was faster.
                        self.journal.arrived(None, None).await?;
                        return Ok(Some(Outcome::Sent));
                    }
                    return Ok(Some(self.back(None, CHANGED).await?));
                };
                if payload.deletes().is_some() {
                    // Everything about it goes, so nothing of it may be new to the mapper.
                    if object.tags != old_tags(payload) {
                        return Ok(Some(self.back(Some(&object), CHANGED).await?));
                    }
                    return self.upload(None, Some(object)).await;
                }
                let mut tags = object.tags.clone();
                match apply(&mut tags, &payload.changes) {
                    Ok(true) => object.tags = tags,
                    Ok(false) => return Ok(Some(self.already_there(&object).await?)),
                    Err(()) => {
                        return Ok(Some(self.back(Some(&object), CHANGED).await?));
                    }
                }
                object
            }
        };
        self.upload(Some(object), old).await
    }

    /// Finds out what became of an upload. Returns whether it has arrived. If not, it cannot arrive any more.
    pub async fn look_up(&self, before: &Unfinished<J::Upload>) -> Result<bool, SendError> {
        let contents = match before.changeset {
            Some(changeset) => {
                let contents = self.close_and_read(changeset).await;
                contents.map_err(SendError::Uncertain)?
            }
            None => Vec::new(),
        };
        if contents.is_empty() {
            let why = "nothing was uploaded";
            self.journal.failed(&before.upload, why).await?;
            return Ok(false);
        }
        // Uploads are applied completely or not at all.
        let found = contents.iter().find(|object| match self.payload.object {
            Some(name) => object.name() == name,
            None => is_new_place(object, self.payload),
        });
        // What was deleted is in there as well.
        let found = found.filter(|_| self.payload.deletes().is_none());
        self.journal.arrived(Some(&before.upload), found).await?;
        Ok(true)
    }

    async fn close_and_read(&self, changeset: i64) -> Result<Vec<Object>, RemoteError> {
        // After closing it, an upload that is still on its way cannot arrive any more.
        let refused = match self.osm.close(changeset).await {
            Ok(()) => None,
            // Without the mapper's permission. It closes itself after an hour, and everyone can see that.
            Err(error) if matches!(error.status, Some(401 | 403)) => Some(error),
            Err(error) => return Err(error),
        };
        let changeset = self.osm.history.changeset(changeset).await?;
        let changeset = changeset.ok_or_else(|| RemoteError::unavailable("no such changeset"))?;
        match refused {
            Some(error) if changeset.open => Err(error),
            _ => self.contents(&changeset).await,
        }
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

    /// Looks for a new place among what this app has sent for the mapper without the journal knowing, for example
    /// because it is an older copy. Writes down what it finds as if the answer had just arrived.
    async fn was_sent_before(&self) -> Result<bool, SendError> {
        let Some(place) = self.payload.location else {
            return Ok(false);
        };
        let history = &self.osm.history;
        // What is still on its way cannot be found yet, so it must not arrive afterwards.
        for changeset in self.unknown(history.open(self.mapper).await).await? {
            self.osm.close(changeset.id).await?;
        }
        let there = history.at(self.mapper, (place.lat, place.lon)).await;
        for changeset in self.unknown(there).await? {
            let contents = self.contents(&changeset).await.map_err(unread)?;
            let mut contents = contents.iter();
            let Some(object) = contents.find(|object| is_new_place(object, self.payload)) else {
                continue;
            };
            let comment = comment(self.payload, &object.tags);
            let upload = self.journal.begin(&comment).await?;
            self.journal.goes_into(&upload, changeset.id).await?;
            self.journal.arrived(Some(&upload), Some(object)).await?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Those of someone's changesets that this app made, but that the journal does not know.
    async fn unknown(
        &self,
        changesets: Result<Vec<Changeset>, RemoteError>,
    ) -> Result<Vec<Changeset>, SendError> {
        let mut unknown = Vec::new();
        for changeset in changesets.map_err(unread)? {
            let made_with = changeset.tags.get("created_by");
            if made_with.is_some_and(|name| is_ours(name))
                && !self.journal.knows(changeset.id).await?
            {
                unknown.push(changeset);
            }
        }
        Ok(unknown)
    }

    async fn already_there(&self, object: &Object) -> Saved<Outcome> {
        self.journal.arrived(None, Some(object)).await?;
        Ok(Outcome::Sent)
    }

    /// Lets the mapper check it again, against the object as it is now.
    async fn back(&self, object: Option<&Object>, why: &'static str) -> Saved<Outcome> {
        self.journal.back(object, why).await?;
        Ok(Outcome::CheckAgain)
    }

    /// Uploads an object, and deletes the one that it replaces, or only deletes one. None if one of them is newer than
    /// what was read. Then nothing was changed.
    async fn upload(
        &self,
        object: Option<Object>,
        old: Option<Object>,
    ) -> Result<Option<Outcome>, SendError> {
        let none = Tags::new();
        let tags = object.as_ref().map_or(&none, |object| &object.tags);
        let comment = comment(self.payload, tags);
        let upload = self.journal.begin(&comment).await?;
        let mut tags = BTreeMap::from([
            ("comment", comment),
            ("created_by", self.made_with.to_owned()),
        ]);
        if self.payload.removes {
            tags.insert("source", "local knowledge".to_owned());
        } else if !self.payload.from_map {
            tags.insert("source", "survey".to_owned());
        }
        let changeset = match self.osm.create_changeset(&tags).await {
            Ok(changeset) => changeset,
            // At worst, an empty changeset stays behind, which closes itself.
            Err(error) => {
                self.journal.failed(&upload, &error.detail).await?;
                return Err(error.into());
            }
        };
        self.journal.goes_into(&upload, changeset).await?;

        let document = change_document(object.as_slice(), old.as_slice(), changeset);
        match self.osm.upload(changeset, document).await {
            Ok(uploaded) => {
                let done = object.and_then(|object| {
                    let mut uploaded = uploaded.into_iter();
                    let done = uploaded
                        .find(|done| done.old_id == object.id && done.object.kind == object.kind)?;
                    Some(Object {
                        id: done.object.id,
                        version: done.version,
                        ..object
                    })
                });
                self.journal.arrived(Some(&upload), done.as_ref()).await?;
                self.close(changeset).await;
                Ok(Some(Outcome::Sent))
            }
            // A clear refusal: nothing was changed.
            Err(error) if error.status.is_some_and(|status| status < 500) => {
                self.journal.failed(&upload, &error.detail).await?;
                self.close(changeset).await;
                match error.status {
                    Some(412) if old.is_some() => Ok(Some(self.back(None, IN_USE).await?)),
                    Some(404 | 409 | 410 | 412) => Ok(None),
                    _ => Err(error.into()),
                }
            }
            // The answer got lost.
            Err(error) => {
                let changeset = Some(changeset);
                if self.look_up(&Unfinished { upload, changeset }).await? {
                    Ok(Some(Outcome::Sent))
                } else {
                    Err(error.into())
                }
            }
        }
    }

    async fn close(&self, changeset: i64) {
        // It closes itself after an hour.
        drop(self.osm.close(changeset).await);
    }
}

/// Everyone may read what was sent before. So if that does not work, it is neither the place nor its
/// mapper that OpenStreetMap refuses, and the next attempt may work.
fn unread(error: RemoteError) -> SendError {
    let wait = wait_of(&error);
    SendError::Remote(RemoteError {
        retry: Retry::Later(wait),
        ..RemoteError::unavailable(error.detail)
    })
}

/// Whether an uploaded object is the new place that the mapper approved.
fn is_new_place(object: &Object, payload: &Payload) -> bool {
    let position = object.lat.zip(object.lon).zip(payload.location);
    object.version == 1
        && object.tags == new_tags(payload)
        && position.is_some_and(|(there, wanted)| distance(there, (wanted.lat, wanted.lon)) < SAME)
}

fn new_tags(payload: &Payload) -> Tags {
    let changes = payload.changes.iter();
    changes
        .filter_map(|change| Some((change.key.clone(), change.new.clone()?)))
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn change(key: &str, old: Option<&str>, new: Option<&str>) -> ApprovedChange {
        ApprovedChange {
            key: key.into(),
            old: old.map(str::to_owned),
            new: new.map(str::to_owned),
            manual_date: false,
        }
    }

    #[test]
    fn a_comment_says_what_changed() {
        let words = |is_new: bool, changes: Vec<ApprovedChange>| {
            let payload = Payload {
                format: 1,
                object: (!is_new).then(|| "node/1".parse().unwrap()),
                version: None,
                replaces: None,
                location: None,
                changes,
                removes: false,
                from_map: false,
            };
            comment(&payload, &Tags::from([("name".into(), "Tea".into())]))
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
    fn a_comment_about_a_removal_names_what_is_gone() {
        let words = |changes| {
            let payload = Payload {
                format: 1,
                object: Some("way/1".parse().unwrap()),
                version: None,
                replaces: None,
                location: None,
                changes,
                removes: true,
                from_map: true,
            };
            comment(&payload, &Tags::new())
        };
        let name = change("name", Some("Tea"), None);
        let kind = change("shop", Some("tea"), None);
        assert_eq!(
            words(vec![name, kind.clone()]),
            "Remove Tea, which is not there any more"
        );
        assert_eq!(words(vec![kind]), "Remove tea, which is not there any more");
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
        // An automatic check keeps a newer date. A correction must match what the mapper saw.
        let date = |new| change("check_date", None, Some(new));
        assert_eq!(on(&[date("2026-12-19")]), Ok((false, current())));
        let mut correction = date("2026-12-19");
        correction.manual_date = true;
        assert_eq!(on(&[correction.clone()]), Err(()));
        correction.old = Some("2026-12-20".into());
        assert!(
            matches!(on(&[correction]), Ok((true, tags)) if tags["check_date"] == "2026-12-19")
        );
        let gone = change("check_date", Some("2026-12-20"), None);
        assert!(matches!(on(&[gone]), Ok((true, tags)) if !tags.contains_key("check_date")));
        assert!(
            matches!(on(&[date("2026-12-24")]), Ok((true, tags)) if tags["check_date"] == "2026-12-24")
        );
    }
}
