//! The photos that the app is working on, from picking them until the app knows what they show.

use std::collections::{HashMap, HashSet};

use pinhole_api::{ReadingState, Ticket, TicketState};

use crate::{cells::Cell, worker::Status};

/// How long the good news stays on the screen, in seconds.
pub const GOOD_NEWS: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// On this phone only.
    Waiting,
    Sending,
    Queued,
    Reading,
    FindingPlace,
    /// Its result is known.
    Done,
    Failed,
}

impl Stage {
    pub fn is_pending(self) -> bool {
        !matches!(self, Self::Done | Self::Failed)
    }

    /// What the signs on a photo say, for those who cannot see them.
    pub fn words(self) -> &'static str {
        match self {
            Self::Waiting => "waiting to be uploaded",
            Self::Sending => "uploading",
            Self::Queued => "waiting to be read",
            Self::Reading => "being read",
            Self::FindingPlace => "finding its place",
            Self::Done => "ready",
            Self::Failed => "could not be read",
        }
    }

    fn is_uploaded(self) -> bool {
        !matches!(self, Self::Waiting | Self::Sending)
    }
}

/// How far a photo has come. Without a ticket, only this phone knows about it.
pub fn stage(ticket: Option<&Ticket>, status: Status) -> Stage {
    match (ticket, status) {
        (Some(ticket), _) if ticket.stuck => Stage::Failed,
        (Some(ticket), _) if ticket.state != TicketState::Working => Stage::Done,
        (Some(ticket), _) => match ticket.reading {
            ReadingState::Waiting => Stage::Queued,
            ReadingState::Reading => Stage::Reading,
            ReadingState::Done => Stage::FindingPlace,
            ReadingState::Failed => Stage::Failed,
        },
        (None, Status::Uploaded) => Stage::Queued,
        (None, Status::Sending) => Stage::Sending,
        (None, Status::Waiting) => Stage::Waiting,
    }
}

/// Each photo and how far it has come, in the order of the cells.
pub fn stages<'a>(
    cells: Vec<Cell>,
    tickets: impl IntoIterator<Item = &'a Ticket>,
) -> Vec<(Cell, Stage)> {
    let by_photo: HashMap<&str, &Ticket> = tickets
        .into_iter()
        .flat_map(|ticket| {
            ticket
                .photos
                .iter()
                .map(move |p| (p.sha256.as_str(), ticket))
        })
        .collect();
    let with_stage = |cell: Cell| {
        let ticket = by_photo.get(cell.sha256.as_str()).copied();
        let stage = stage(ticket, cell.status);
        (cell, stage)
    };
    cells.into_iter().map(with_stage).collect()
}

/// Photos that came together. They stay together until all are done.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Batch {
    photos: HashSet<String>,
    pub is_done: bool,
    /// Since when the good news is on the screen.
    pub shown_at: Option<f64>,
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.photos.is_empty()
    }

    /// Adds what is new, and notices when everything is done.
    pub fn update(&mut self, stages: &[(Cell, Stage)], copying: usize) {
        let pending = stages.iter().filter(|(_, stage)| stage.is_pending());
        let pending: Vec<_> = pending.map(|(cell, _)| cell.sha256.clone()).collect();
        if pending.is_empty() && copying == 0 {
            self.is_done = !self.photos.is_empty();
            return;
        }
        if self.is_done {
            *self = Self::default();
        }
        self.photos.extend(pending);
    }

    pub fn view<'a>(&self, stages: &'a [(Cell, Stage)], copying: usize, sent: f32) -> View<'a> {
        let is_ours = |(cell, _): &&(Cell, Stage)| self.photos.contains(&cell.sha256);
        let photos: Vec<_> = stages.iter().filter(is_ours).collect();
        let count = |wanted: fn(Stage) -> bool| photos.iter().filter(|p| wanted(p.1)).count();
        View {
            total: photos.len() + copying,
            copying,
            uploaded: count(Stage::is_uploaded),
            reading: count(|stage| stage == Stage::Reading),
            finding: count(|stage| stage == Stage::FindingPlace),
            finished: count(|stage| !stage.is_pending()),
            failed: count(|stage| stage == Stage::Failed),
            sending: if count(|stage| stage == Stage::Sending) > 0 {
                sent
            } else {
                0.0
            },
            photos,
        }
    }
}

/// What the panel shows about a batch.
#[derive(Debug, PartialEq)]
pub struct View<'a> {
    pub photos: Vec<&'a (Cell, Stage)>,
    pub total: usize,
    /// Still being copied from the gallery.
    pub copying: usize,
    pub uploaded: usize,
    pub reading: usize,
    pub finding: usize,
    /// Done or failed.
    pub finished: usize,
    pub failed: usize,
    /// How much of the next photo is on its way.
    pub sending: f32,
}

impl View<'_> {
    /// How much has reached the server, and how much is finished, from 0 to 1.
    pub fn progress(&self) -> (f32, f32) {
        let share = |n: f32| n / self.total.max(1) as f32;
        (
            share(self.uploaded as f32 + self.sending),
            share(self.finished as f32),
        )
    }

    /// On the server, and not looked at yet.
    pub fn queued(&self) -> usize {
        self.uploaded
            .saturating_sub(self.finished + self.reading + self.finding)
    }

    pub fn title(&self, is_offline: bool) -> String {
        let Self {
            total,
            copying,
            uploaded,
            reading,
            finding,
            ..
        } = *self;
        if copying == total {
            return "Getting your photos…".into();
        }
        if is_offline && uploaded < total {
            return format!("No connection, {uploaded} of {total} uploaded");
        }
        let mut parts = Vec::new();
        if uploaded < total {
            parts.push(format!("Uploading {} of {total}", uploaded + 1));
        }
        if reading > 0 {
            parts.push(format!("Reading {reading}"));
        } else if finding > 0 {
            parts.push("Finding places".into());
        }
        let queued = self.queued();
        if uploaded == total && queued > 0 {
            parts.push(format!("{queued} queued"));
        }
        parts.join(" · ")
    }

    /// The good news, once everything is finished.
    pub fn result(&self) -> String {
        let ready = crate::labels::count(self.total - self.failed, "photo");
        match self.failed {
            0 => format!("{ready} ready"),
            failed => format!("{ready} ready, {failed} could not be read"),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use pinhole_api::Photo;

    use super::*;
    use crate::review::tests::ticket;

    fn cell(sha256: &str, status: Status) -> Cell {
        Cell {
            sha256: sha256.into(),
            captured_local: None,
            status,
        }
    }

    fn on_server(sha256: &str, state: TicketState) -> Ticket {
        let mut ticket = ticket(sha256, state);
        ticket.photos = vec![Photo {
            id: String::new(),
            sha256: sha256.into(),
            width: 3,
            height: 4,
            captured_local: None,
            captured_offset: None,
            read_by: None,
        }];
        ticket
    }

    #[test]
    fn photos_go_through_their_stages() {
        let mut broken = on_server("e", TicketState::Working);
        broken.stuck = true;
        let mut reading = on_server("c", TicketState::Working);
        reading.reading = ReadingState::Reading;
        let tickets = [
            reading,
            on_server("d", TicketState::NeedsReview),
            broken,
            on_server("f", TicketState::Working),
        ];
        let cells = [
            ("a", Status::Waiting),
            ("b", Status::Sending),
            ("x", Status::Uploaded),
            ("c", Status::Uploaded),
            ("d", Status::Uploaded),
            ("e", Status::Uploaded),
            ("f", Status::Uploaded),
        ];
        let cells = cells.map(|(name, status)| cell(name, status)).to_vec();
        let all: Vec<_> = stages(cells, &tickets).into_iter().map(|s| s.1).collect();
        use Stage::{Done, Failed, FindingPlace, Queued, Reading, Sending, Waiting};
        assert_eq!(
            all,
            [
                Waiting,
                Sending,
                Queued,
                Reading,
                Done,
                Failed,
                FindingPlace
            ]
        );
    }

    #[test]
    fn a_batch_stays_together_until_it_is_done() {
        let photos = |stages: [Stage; 4]| -> Vec<_> {
            let names = ["old", "a", "b", "c"].iter().zip(stages);
            names
                .map(|(name, stage)| (cell(name, Status::Uploaded), stage))
                .collect()
        };
        use Stage::{Done, Failed, Reading, Sending, Waiting};
        let mut batch = Batch::default();
        batch.update(&photos([Done; 4]), 0);
        assert!(!batch.is_done && batch.is_empty());

        // Three new ones, of which nothing is known at first.
        batch.update(&[], 3);
        assert_eq!(batch.view(&[], 3, 0.0).title(false), "Getting your photos…");
        let now = photos([Done, Done, Sending, Waiting]);
        batch.update(&photos([Done, Waiting, Waiting, Waiting]), 0);
        batch.update(&now, 0);
        assert!(!batch.is_done);
        let view = batch.view(&now, 0, 0.5);
        assert_eq!((view.total, view.uploaded, view.finished), (3, 1, 1));
        assert_eq!(view.progress(), (0.5, 1.0 / 3.0));
        assert_eq!(view.title(false), "Uploading 2 of 3");
        assert_eq!(view.title(true), "No connection, 1 of 3 uploaded");
        let now = photos([Done, Reading, Reading, Sending]);
        assert_eq!(
            batch.view(&now, 0, 0.9).title(false),
            "Uploading 3 of 3 · Reading 2"
        );
        let now = photos([Done, Reading, Reading, Stage::Queued]);
        assert_eq!(
            batch.view(&now, 0, 0.0).title(false),
            "Reading 2 · 1 queued"
        );
        let now = photos([Done, Done, Done, Stage::FindingPlace]);
        assert_eq!(batch.view(&now, 0, 0.0).title(false), "Finding places");

        let end = photos([Done, Done, Failed, Done]);
        batch.update(&end, 0);
        assert!(batch.is_done);
        assert_eq!(
            batch.view(&end, 0, 0.0).result(),
            "2 photos ready, 1 could not be read"
        );

        // The next ones are a new batch.
        let more = photos([Reading, Done, Done, Done]);
        batch.update(&more, 0);
        assert_eq!(batch.view(&more, 0, 0.0).total, 1);
        assert!(!batch.is_done);
    }
}
