//! Photos in the order they were taken: those that the server knows, and new ones.
//!
//! A photo keeps its place when the server hears of it, because its hash and time stay the same.

use std::collections::BTreeMap;

use pinhole_api::Photo;

use crate::worker::LocalPhoto;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub sha256: String,
    pub captured_local: Option<String>,
}

/// In the order the photos were taken, as the server sorts them too.
pub fn cells<'a>(
    server: impl IntoIterator<Item = &'a Photo>,
    local: impl IntoIterator<Item = &'a LocalPhoto>,
) -> Vec<Cell> {
    let mut all = BTreeMap::new();
    let server = server
        .into_iter()
        .map(|photo| (&photo.sha256, &photo.captured_local));
    let local = local
        .into_iter()
        .map(|photo| (&photo.sha256, &photo.captured_local));
    for (sha256, time) in server.chain(local) {
        let cell = Cell {
            sha256: sha256.clone(),
            captured_local: time.clone(),
        };
        all.insert((time.is_none(), time.clone(), sha256.clone()), cell);
    }
    all.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::Status;

    fn local(sha256: &str, time: Option<&str>) -> LocalPhoto {
        LocalPhoto {
            walk_id: "w".into(),
            sha256: sha256.into(),
            captured_local: time.map(str::to_owned),
            status: Status::Waiting,
        }
    }

    fn on_server(sha256: &str, time: Option<&str>) -> Photo {
        Photo {
            id: format!("id-{sha256}"),
            sha256: sha256.into(),
            width: 3,
            height: 4,
            captured_local: time.map(str::to_owned),
            captured_offset: None,
            read_by: None,
            on_server: false,
        }
    }

    #[test]
    fn a_photo_keeps_its_place_from_picking_to_the_server() {
        let (early, late) = (Some("2026-12-24T19:00:00"), Some("2026-12-24T19:05:00"));
        let order = |cells: Vec<Cell>| cells.into_iter().map(|c| c.sha256).collect::<Vec<_>>();
        let mut phone = vec![local("c", None), local("a", late), local("b", early)];
        let nothing: [Photo; 0] = [];
        let expected = ["b", "a", "c"];
        assert_eq!(order(cells(&nothing, &phone)), expected);
        phone[2].status = Status::Added;
        assert_eq!(order(cells(&nothing, &phone)), expected);
        // The server knows one of them, before and after the phone has forgotten it.
        let server = [on_server("b", early)];
        assert_eq!(order(cells(&server, &phone)), expected);
        phone.pop();
        assert_eq!(order(cells(&server, &phone)), expected);
    }
}
