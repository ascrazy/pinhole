//! What a mapper has changed on the map, with whatever app, from OpenStreetMap's public history.

use std::collections::{BTreeSet, HashMap};

use crate::data::{
    Bounds, Deed, Edit, EditDetail, EditedObject, EditedTag, Edits, Location, ObjectId, ObjectType,
    Tags, kinds,
};

use crate::{
    osm::{
        Changed, Object,
        history::{Changeset, History, Page},
    },
    places::distance,
    remote::{RemoteError, Web},
    rules::hours,
    send,
};

/// Edits with more changes are only counted. Those are imports, and nobody reads them on a phone.
const MOST: u32 = 1000;
/// How many objects of one edit are listed.
const LISTED: usize = 100;
/// Apps round positions, which moves points a little.
const MOVED: f64 = 0.5;

/// What matters most about a place, in this order.
const FIRST: [&str; 11] = [
    "opening_hours",
    "phone",
    "contact:phone",
    "website",
    "contact:website",
    "email",
    "contact:email",
    "addr:street",
    "addr:housenumber",
    "level",
    "wheelchair",
];

/// The edits of an account, newest first.
pub async fn page(
    history: &History<impl Web>,
    site: &str,
    user: i64,
    before: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<Edits, RemoteError> {
    let Page { changesets, next } = history.page(user, before).await?;
    let edits = changesets
        .into_iter()
        // Something went wrong there before anything was changed.
        .filter(|changeset| changeset.changes_count > 0)
        .map(|changeset| edit(site, changeset))
        .collect();
    Ok(Edits { edits, next })
}

/// One edit and what it changed. None if this account has no such edit.
pub async fn detail(
    history: &History<impl Web>,
    site: &str,
    user: i64,
    id: i64,
) -> Result<Option<EditDetail>, RemoteError> {
    let changeset = history.changeset(id).await?;
    let Some(changeset) = changeset.filter(|changeset| changeset.uid == Some(user)) else {
        return Ok(None);
    };
    let edit = edit(site, changeset);
    if edit.change_count > MOST {
        return Ok(Some(EditDetail {
            left_out: edit.change_count,
            edit,
            objects: Vec::new(),
            bare_points: 0,
        }));
    }
    let steps = joined(history.changes(id).await?);
    let old: Vec<_> = steps
        .iter()
        .filter(|step| step.before > 0)
        .map(|step| (step.last.object.name(), step.before))
        .collect();
    let old = history.versions(&old).await?;
    let (mut objects, bare_points) = describe(steps, old);
    let left_out = objects.len().saturating_sub(LISTED) as u32;
    objects.truncate(LISTED);
    Ok(Some(EditDetail {
        edit,
        objects,
        bare_points,
        left_out,
    }))
}

fn edit(site: &str, mut changeset: Changeset) -> Edit {
    let mut tag = |key: &str| {
        let value = changeset.tags.remove(key)?;
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_owned())
    };
    let (comment, made_with) = (tag("comment"), tag("created_by"));
    let corner = |lat: Option<f64>, lon: Option<f64>| lat.zip(lon);
    let bounds = corner(changeset.min_lat, changeset.min_lon)
        .zip(corner(changeset.max_lat, changeset.max_lon))
        .map(|((south, west), (north, east))| Bounds {
            south,
            west,
            north,
            east,
        });
    Edit {
        id: changeset.id,
        created_at: changeset.created_at,
        comment,
        by_pinhole: made_with.as_deref().is_some_and(send::is_ours),
        made_with,
        change_count: changeset.changes_count,
        bounds,
        url: format!("{}/changeset/{}", site.trim_end_matches('/'), changeset.id),
        // OpenStreetMap does not know it.
        source: None,
    }
}

/// What a changeset did to one object.
struct Step {
    /// The object's version before, or 0 if it was new.
    before: i64,
    last: Changed,
}

/// A changeset can change an object several times. Only the beginning and the end count.
fn joined(changes: Vec<Changed>) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    let mut known: HashMap<ObjectId, usize> = HashMap::new();
    for last in changes {
        let name = last.object.name();
        if let Some(n) = known.get(&name) {
            steps[*n].last = last;
        } else {
            known.insert(name, steps.len());
            steps.push(Step {
                before: last.object.version - 1,
                last,
            });
        }
    }
    // Added and deleted at once, as if it had never been there.
    steps.retain(|step| step.before > 0 || !step.last.deleted);
    steps
}

/// The objects that say something, and the number of points without tags.
fn describe(steps: Vec<Step>, old: Vec<Object>) -> (Vec<EditedObject>, u32) {
    let old: HashMap<_, _> = old
        .into_iter()
        .map(|object| (object.name(), object))
        .collect();
    let (mut objects, mut bare_points) = (Vec::new(), 0);
    for step in steps {
        let before = old.get(&step.last.object.name());
        let after = &step.last.object;
        let has_tags = !after.tags.is_empty() || before.is_some_and(|old| !old.tags.is_empty());
        if after.kind == ObjectType::Node && !has_tags {
            bare_points += 1;
        } else {
            objects.push(compare(&step, before));
        }
    }
    // A line often only got another shape because something was added next to it.
    let is_minor = |object: &EditedObject| object.changes.is_empty() && object.moved_m.is_none();
    let unnamed = |object: &EditedObject| !object.tags.contains_key("name");
    objects.sort_by_key(|object| (is_minor(object), unnamed(object)));
    (objects, bare_points)
}

fn compare(step: &Step, before: Option<&Object>) -> EditedObject {
    let after = &step.last.object;
    let deed = match (step.before, step.last.deleted) {
        (_, true) => Deed::Deleted,
        (0, false) => Deed::Added,
        _ => Deed::Changed,
    };
    let none = Tags::new();
    let old = before.map_or(&none, |before| &before.tags);
    let position = |object: &Object| object.lat.zip(object.lon);
    let (from, to) = (before.and_then(position), position(after));
    let moved = from.zip(to).map(|(from, to)| distance(from, to));
    EditedObject {
        object: after.name(),
        deed,
        location: to.or(from).map(|(lat, lon)| Location { lat, lon }),
        // Without the version before, nobody knows what is new.
        changes: if deed == Deed::Added || before.is_some() {
            tags(old, &after.tags)
        } else {
            Vec::new()
        },
        tags: if step.last.deleted { old } else { &after.tags }.clone(),
        moved_m: moved.filter(|metres| *metres >= MOVED),
        reshaped: deed == Deed::Changed
            && before.is_some_and(|before| {
                before.nodes != after.nodes || before.members != after.members
            }),
    }
}

/// The tags that differ, the most important ones first.
fn tags(old: &Tags, new: &Tags) -> Vec<EditedTag> {
    let keys: BTreeSet<_> = old.keys().chain(new.keys()).collect();
    let mut keys: Vec<_> = keys
        .into_iter()
        .filter(|key| old.get(*key) != new.get(*key))
        .collect();
    keys.sort_by_key(|key| rank(key));
    keys.into_iter()
        .map(|key| {
            let (old, new) = (old.get(key), new.get(key));
            let hours = |value: Option<&String>| {
                hours::as_on_sign(value.filter(|_| key == "opening_hours")?)
            };
            EditedTag {
                key: key.clone(),
                old_hours: hours(old),
                new_hours: hours(new),
                old: old.cloned(),
                new: new.cloned(),
            }
        })
        .collect()
}

fn rank(key: &str) -> usize {
    let place = |all: &[&str]| all.iter().position(|known| *known == key);
    if key == "name" {
        0
    } else if let Some(n) = place(&kinds::KEYS) {
        1 + n
    } else if let Some(n) = place(&FIRST) {
        1 + kinds::KEYS.len() + n
    } else {
        let is_date = key.starts_with("check_date") || key.starts_with("survey:date");
        100 + usize::from(is_date)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn object(name: &str, version: i64, tags: &[(&str, &str)]) -> Object {
        let name: ObjectId = name.parse().unwrap();
        let is_node = name.kind == ObjectType::Node;
        Object {
            kind: name.kind,
            id: name.id,
            version,
            lat: is_node.then_some(52.0),
            lon: is_node.then_some(21.0),
            tags: tags
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
            nodes: Vec::new(),
            members: Vec::new(),
        }
    }

    fn after(object: Object) -> Changed {
        Changed {
            object,
            deleted: false,
        }
    }

    fn gone(name: &str, version: i64) -> Changed {
        Changed {
            object: Object {
                lat: None,
                lon: None,
                ..object(name, version, &[])
            },
            deleted: true,
        }
    }

    fn all(changes: Vec<Changed>, old: Vec<Object>) -> (Vec<EditedObject>, u32) {
        describe(joined(changes), old)
    }

    #[test]
    fn a_change_says_what_was_there_before() {
        let old = object(
            "node/1",
            3,
            &[("name", "Tea"), ("fax", "1"), ("shop", "tea")],
        );
        let mut new = object(
            "node/1",
            4,
            &[
                ("check_date", "2026-12-24"),
                ("name", "Tea"),
                ("opening_hours", "Mo-Fr 09:00-17:00"),
                ("shop", "coffee"),
            ],
        );
        new.lat = Some(52.0001);
        let (objects, _) = all(vec![after(new)], vec![old]);
        let tea = &objects[0];
        let changes: Vec<_> = tea
            .changes
            .iter()
            .map(|tag| (tag.key.as_str(), tag.old.as_deref(), tag.new.as_deref()))
            .collect();
        assert_eq!(
            changes,
            [
                ("shop", Some("tea"), Some("coffee")),
                ("opening_hours", None, Some("Mo-Fr 09:00-17:00")),
                ("fax", Some("1"), None),
                ("check_date", None, Some("2026-12-24")),
            ]
        );
        assert_eq!(tea.changes[1].new_hours.as_ref().unwrap()[0].days.len(), 5);
        assert_eq!(tea.deed, Deed::Changed);
        assert!((tea.moved_m.unwrap() - 11.1).abs() < 0.1 && !tea.reshaped);
    }

    #[test]
    fn what_is_deleted_still_has_its_name_and_position() {
        let old = object("node/1", 3, &[("name", "Tea")]);
        let (objects, _) = all(vec![gone("node/1", 4)], vec![old]);
        assert_eq!(objects[0].deed, Deed::Deleted);
        assert_eq!(objects[0].tags["name"], "Tea");
        assert!(objects[0].location.is_some() && objects[0].moved_m.is_none());
        assert_eq!(objects[0].changes[0].new, None);
    }

    #[test]
    fn several_changes_of_one_object_are_one() {
        let step = |version, name| after(object("node/1", version, &[("name", name)]));
        let old = object("node/1", 1, &[("name", "A")]);
        let (objects, _) = all(vec![step(2, "B"), step(3, "C")], vec![old]);
        let name = &objects[0].changes[0];
        assert_eq!((objects.len(), name.old.as_deref()), (1, Some("A")));
        assert_eq!(name.new.as_deref(), Some("C"));
        // Added in the same edit.
        let (objects, _) = all(vec![step(1, "A"), step(2, "B")], vec![]);
        assert_eq!(objects[0].deed, Deed::Added);
        let (objects, bare) = all(vec![step(1, "A"), gone("node/1", 2)], vec![]);
        assert_eq!((objects.len(), bare), (0, 0));
    }

    #[test]
    fn corners_are_only_counted_and_what_matters_comes_first() {
        let line = |version, nodes| Object {
            nodes,
            ..object("way/9", version, &[("building", "yes")])
        };
        let changes = vec![
            after(object("node/1", 1, &[])),
            gone("node/2", 5),
            after(line(2, vec![1, 3, 1])),
            after(object("node/5", 1, &[("barrier", "gate")])),
            after(object("node/4", 1, &[("name", "Tea")])),
        ];
        let old = vec![line(1, vec![2, 3, 2]), object("node/2", 4, &[])];
        let (objects, bare) = all(changes, old);
        let names: Vec<_> = objects.iter().map(|o| o.object.to_string()).collect();
        assert_eq!(names, ["node/4", "node/5", "way/9"]);
        assert_eq!(bare, 2);
        assert!(objects[2].reshaped && objects[2].changes.is_empty());
    }

    #[test]
    fn a_hidden_version_is_not_taken_for_an_empty_one() {
        let new = object("node/1", 4, &[("name", "Tea")]);
        let (objects, _) = all(vec![after(new)], vec![]);
        assert_eq!(objects[0].deed, Deed::Changed);
        assert!(objects[0].changes.is_empty());
    }
}
