//! Names of objects in OpenStreetMap, such as `node/123`.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::data::{UnknownValue, text::text_enum};

text_enum!(
    #[derive(PartialOrd, Ord)]
    ObjectType {
        Node = "node",
        Way = "way",
        Relation = "relation",
    }
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ObjectId {
    pub kind: ObjectType,
    pub id: i64,
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.kind.as_str(), self.id)
    }
}

impl FromStr for ObjectId {
    type Err = UnknownValue;

    fn from_str(text: &str) -> Result<Self, UnknownValue> {
        let parts = text.split_once('/').and_then(|(kind, id)| {
            let id = id.parse().ok().filter(|id| *id > 0)?;
            Some((kind, id))
        });
        let (kind, id) = parts.ok_or_else(|| UnknownValue {
            kind: "ObjectId",
            value: text.to_owned(),
        })?;
        Ok(Self {
            kind: ObjectType::try_from(kind.to_owned())?,
            id,
        })
    }
}

impl TryFrom<String> for ObjectId {
    type Error = UnknownValue;

    fn try_from(text: String) -> Result<Self, UnknownValue> {
        text.parse()
    }
}

impl From<ObjectId> for String {
    fn from(object: ObjectId) -> Self {
        object.to_string()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn objects_are_named_by_type_and_number() {
        let object: ObjectId = "way/42".parse().unwrap();
        assert_eq!((object.kind, object.id), (ObjectType::Way, 42));
        assert_eq!(object.to_string(), "way/42");
        for wrong in ["way", "way/", "way/-1", "way/0", "street/1", "way/1/2"] {
            assert!(wrong.parse::<ObjectId>().is_err(), "{wrong}");
        }
    }
}
