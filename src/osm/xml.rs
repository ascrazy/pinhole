//! The XML that the editing API speaks.

use std::{collections::BTreeMap, fmt::Write};

use osm_companion_api::{ObjectId, ObjectType, Tags};
use roxmltree::{Document, Node};

use super::{Member, Object};
use crate::remote::RemoteError;

/// What became of one uploaded object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uploaded {
    /// The placeholder, for a new object.
    pub old_id: i64,
    pub object: ObjectId,
    pub version: i64,
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Otherwise a line break in an attribute becomes a space.
            '\n' | '\r' | '\t' => {
                let _ = write!(out, "&#{};", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

fn tag(key: &str, value: &str) -> String {
    format!("<tag k=\"{}\" v=\"{}\"/>", escape(key), escape(value))
}

pub fn changeset(tags: &BTreeMap<&str, String>) -> String {
    let tags: String = tags.iter().map(|(key, value)| tag(key, value)).collect();
    format!("<osm><changeset>{tags}</changeset></osm>")
}

fn element(object: &Object, changeset: i64) -> String {
    let kind = object.kind.as_str();
    let mut out = format!(
        "<{kind} id=\"{}\" version=\"{}\" changeset=\"{changeset}\"",
        object.id, object.version
    );
    if let Some((lat, lon)) = object.lat.zip(object.lon) {
        // OpenStreetMap keeps seven decimals.
        let _ = write!(out, " lat=\"{lat:.7}\" lon=\"{lon:.7}\"");
    }
    out.push('>');
    for node in &object.nodes {
        let _ = write!(out, "<nd ref=\"{node}\"/>");
    }
    for member in &object.members {
        let _ = write!(
            out,
            "<member type=\"{}\" ref=\"{}\" role=\"{}\"/>",
            member.kind.as_str(),
            member.id,
            escape(&member.role)
        );
    }
    for (key, value) in &object.tags {
        out.push_str(&tag(key, value));
    }
    let _ = write!(out, "</{kind}>");
    out
}

/// New objects have a negative ID. Everything is applied together, or nothing.
pub fn change_document(objects: &[Object], deleted: &[Object], changeset: i64) -> String {
    let block = |name: &str, new: bool| {
        let elements: String = objects
            .iter()
            .filter(|object| (object.id < 0) == new)
            .map(|object| element(object, changeset))
            .collect();
        if elements.is_empty() {
            elements
        } else {
            format!("<{name}>{elements}</{name}>")
        }
    };
    let delete = deleted.iter().map(|object| {
        let bare = Object {
            tags: Tags::new(),
            ..object.clone()
        };
        format!("<delete>{}</delete>", element(&bare, changeset))
    });
    format!(
        "<osmChange version=\"0.6\" generator=\"Pinhole\">{}{}{}</osmChange>",
        block("create", true),
        block("modify", false),
        delete.collect::<String>()
    )
}

fn read(body: &[u8]) -> Result<&str, RemoteError> {
    std::str::from_utf8(body).map_err(|error| RemoteError::unavailable(format!("not XML: {error}")))
}

fn parse(text: &str) -> Result<Document<'_>, RemoteError> {
    Document::parse(text).map_err(|error| RemoteError::unavailable(format!("not XML: {error}")))
}

fn number(node: Node, name: &str) -> Option<i64> {
    node.attribute(name)?.parse().ok()
}

fn kind(node: Node) -> Option<ObjectType> {
    ObjectType::try_from(node.tag_name().name().to_owned()).ok()
}

pub fn uploaded(body: &[u8]) -> Result<Vec<Uploaded>, RemoteError> {
    let text = read(body)?;
    let document = parse(text)?;
    let results = document.root_element().children().filter(Node::is_element);
    // What was deleted has no new number.
    let is_left = |node: &Node| node.has_attribute("new_id") || !node.has_attribute("old_id");
    results
        .filter(is_left)
        .map(|node| {
            Some(Uploaded {
                old_id: number(node, "old_id")?,
                object: ObjectId {
                    kind: kind(node)?,
                    id: number(node, "new_id")?,
                },
                version: number(node, "new_version")?,
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(|| RemoteError::unavailable("unusable upload result"))
}

/// An object as a changeset left it.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    /// Without tags and position if it was deleted.
    pub object: Object,
    pub deleted: bool,
}

/// Everything in a changeset, in the order in which it was changed.
pub fn changes(body: &[u8]) -> Result<Vec<Changed>, RemoteError> {
    let text = read(body)?;
    let document = parse(text)?;
    let object = |node: Node| {
        let all = |name: &'static str| {
            node.children()
                .filter(move |child| child.has_tag_name(name))
        };
        Some(Object {
            kind: kind(node)?,
            id: number(node, "id")?,
            version: number(node, "version")?,
            lat: node.attribute("lat").and_then(|lat| lat.parse().ok()),
            lon: node.attribute("lon").and_then(|lon| lon.parse().ok()),
            tags: all("tag")
                .filter_map(|tag| Some((tag.attribute("k")?.into(), tag.attribute("v")?.into())))
                .collect(),
            nodes: all("nd").filter_map(|nd| number(nd, "ref")).collect(),
            members: all("member")
                .filter_map(|member| {
                    Some(Member {
                        kind: ObjectType::try_from(member.attribute("type")?.to_owned()).ok()?,
                        id: number(member, "ref")?,
                        role: member.attribute("role")?.into(),
                    })
                })
                .collect(),
        })
    };
    let blocks = document.root_element().children();
    let changed = blocks.flat_map(|block| {
        let deleted = block.has_tag_name("delete");
        block.children().filter_map(move |node| {
            let object = object(node)?;
            Some(Changed { object, deleted })
        })
    });
    Ok(changed.collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn everything_of_an_object_is_sent_back() {
        let tags = Tags::from([("name".into(), "Tea & \"Co\" <3".into())]);
        let node = Object::new_node(-1, (52.123_456_789, 21.0), tags.clone());
        let way = Object {
            kind: ObjectType::Way,
            id: 5,
            version: 2,
            lat: None,
            lon: None,
            nodes: vec![7, 8, 7],
            ..node.clone()
        };
        let relation = Object {
            kind: ObjectType::Relation,
            nodes: vec![],
            members: vec![Member {
                kind: ObjectType::Way,
                id: 9,
                role: "outer".into(),
            }],
            tags: Tags::new(),
            ..way.clone()
        };
        let gone = Object {
            id: 6,
            version: 4,
            ..node.clone()
        };
        let document = change_document(&[node, way.clone(), relation.clone()], &[gone], 42);
        assert_eq!(
            document,
            "<osmChange version=\"0.6\" generator=\"Pinhole\">\
             <create><node id=\"-1\" version=\"0\" changeset=\"42\" lat=\"52.1234568\" lon=\"21.0000000\">\
             <tag k=\"name\" v=\"Tea &amp; &quot;Co&quot; &lt;3\"/></node></create>\
             <modify><way id=\"5\" version=\"2\" changeset=\"42\"><nd ref=\"7\"/><nd ref=\"8\"/><nd ref=\"7\"/>\
             <tag k=\"name\" v=\"Tea &amp; &quot;Co&quot; &lt;3\"/></way>\
             <relation id=\"5\" version=\"2\" changeset=\"42\"><member type=\"way\" ref=\"9\" role=\"outer\"/>\
             </relation></modify>\
             <delete><node id=\"6\" version=\"4\" changeset=\"42\" lat=\"52.1234568\" lon=\"21.0000000\">\
             </node></delete></osmChange>"
        );
        let read = changes(document.as_bytes()).unwrap();
        assert_eq!((read.len(), &read[0].object.tags), (4, &tags));
        assert_eq!((&read[1].object, &read[2].object), (&way, &relation));
        let deleted: Vec<_> = read.iter().map(|changed| changed.deleted).collect();
        assert_eq!(deleted, [false, false, false, true]);
    }

    #[test]
    fn upload_results_are_understood() {
        let answer = br#"<?xml version="1.0"?><diffResult version="0.6">
            <node old_id="-1" new_id="77" new_version="1"/>
            <way old_id="5" new_id="5" new_version="3"/><node old_id="6"/></diffResult>"#;
        let results = uploaded(answer).unwrap();
        assert_eq!(results.len(), 2, "one was deleted");
        assert_eq!(results[0].old_id, -1);
        assert_eq!(results[0].object.to_string(), "node/77");
        assert_eq!(
            (results[1].object.to_string().as_str(), results[1].version),
            ("way/5", 3)
        );
        assert!(uploaded(b"<diffResult><node/></diffResult>").is_err());
        assert!(uploaded(b"no").is_err());
    }
}
