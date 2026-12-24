//! The photos of a walk as the grid shows them: those on the server and those still on the way.
//!
//! A photo keeps its place while it is uploaded, because its hash and time stay the same.

use std::collections::BTreeMap;

use osm_companion_api::{Cover, Photo};

use crate::worker::{LocalPhoto, Status};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub sha256: String,
    pub captured_local: Option<String>,
    pub status: Status,
}

/// What a photo on the server is called and when it was taken.
pub trait OnServer {
    fn sha256(&self) -> &str;
    fn captured_local(&self) -> Option<&String>;
}

impl OnServer for Photo {
    fn sha256(&self) -> &str {
        &self.sha256
    }
    fn captured_local(&self) -> Option<&String> {
        self.captured_local.as_ref()
    }
}

impl OnServer for Cover {
    fn sha256(&self) -> &str {
        &self.sha256
    }
    fn captured_local(&self) -> Option<&String> {
        self.captured_local.as_ref()
    }
}

/// In the order the photos were taken, as the server sorts them too.
pub fn cells<'a, P: OnServer + 'a>(
    server: impl IntoIterator<Item = &'a P>,
    local: impl IntoIterator<Item = &'a LocalPhoto>,
) -> Vec<Cell> {
    let mut all = BTreeMap::new();
    let mut put = |sha256: &str, time: Option<&String>, status| {
        let cell = Cell {
            sha256: sha256.to_owned(),
            captured_local: time.cloned(),
            status,
        };
        all.insert((time.is_none(), time.cloned(), sha256.to_owned()), cell);
    };
    for photo in local {
        put(&photo.sha256, photo.captured_local.as_ref(), photo.status);
    }
    // The server has the last word.
    for photo in server {
        put(photo.sha256(), photo.captured_local(), Status::Uploaded);
    }
    all.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(sha256: &str, time: Option<&str>, status: Status) -> LocalPhoto {
        LocalPhoto {
            walk_id: "w".into(),
            sha256: sha256.into(),
            captured_local: time.map(str::to_owned),
            status,
        }
    }

    fn cover(sha256: &str, time: Option<&str>) -> Cover {
        Cover {
            id: format!("id-{sha256}"),
            sha256: sha256.into(),
            captured_local: time.map(str::to_owned),
        }
    }

    #[test]
    fn a_photo_keeps_its_place_from_picking_to_the_server() {
        let (early, late) = (Some("2026-12-24T19:00:00"), Some("2026-12-24T19:05:00"));
        let order = |cells: Vec<Cell>| cells.into_iter().map(|c| c.sha256).collect::<Vec<_>>();
        let mut phone = vec![
            local("c", None, Status::Waiting),
            local("a", late, Status::Waiting),
            local("b", early, Status::Sending),
        ];
        let nothing: [Cover; 0] = [];
        let expected = ["b", "a", "c"];
        assert_eq!(order(cells(&nothing, &phone)), expected);
        phone[2].status = Status::Uploaded;
        assert_eq!(order(cells(&nothing, &phone)), expected);
        // The server knows one of them, before and after the phone has forgotten it.
        let server = [cover("b", early)];
        assert_eq!(order(cells(&server, &phone)), expected);
        phone.pop();
        let merged = cells(&server, &phone);
        assert_eq!(
            (merged[0].status, merged[1].status),
            (Status::Uploaded, Status::Waiting)
        );
        assert_eq!(order(merged), expected);
    }
}
