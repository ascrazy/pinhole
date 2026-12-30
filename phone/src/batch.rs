//! The photos that the app is working on, from picking them until the app knows what they show.

use std::collections::{HashMap, HashSet};

use pinhole_api::{ReadingState, Ticket, TicketState};

use crate::cells::Cell;

/// How long the good news stays on the screen, in seconds.
pub const GOOD_NEWS: f64 = 4.0;
/// The same if photos were left out, which nobody expects.
pub const MIXED_NEWS: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Queued,
    Reading,
    FindingPlace,
    /// Its result is known.
    Done,
    Failed,
    /// It is not read yet, and only another phone has it. Nothing happens with it here.
    Elsewhere,
}

impl Stage {
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Queued | Self::Reading | Self::FindingPlace)
    }

    /// What the signs on a photo say, for those who cannot see them.
    pub fn words(self) -> &'static str {
        match self {
            Self::Queued => "waiting to be read",
            Self::Reading => "being read",
            Self::FindingPlace => "finding its place",
            Self::Done => "ready",
            Self::Failed => "could not be read",
            Self::Elsewhere => "not on this phone",
        }
    }

    /// Whether it is known what the photo shows.
    fn is_read(self) -> bool {
        matches!(self, Self::FindingPlace | Self::Done | Self::Failed)
    }
}

/// How far a photo has come. Without a ticket, only this phone knows about it.
pub fn stage(ticket: Option<&Ticket>, can_be_read: impl Fn(&Ticket) -> bool) -> Stage {
    let Some(ticket) = ticket else {
        return Stage::Queued;
    };
    match ticket.reading {
        _ if ticket.stuck => Stage::Failed,
        _ if ticket.state != TicketState::Working => Stage::Done,
        ReadingState::Done => Stage::FindingPlace,
        ReadingState::Failed => Stage::Failed,
        _ if !can_be_read(ticket) => Stage::Elsewhere,
        ReadingState::Waiting => Stage::Queued,
        ReadingState::Reading => Stage::Reading,
    }
}

/// Each photo and how far it has come, in the order of the cells.
pub fn stages<'a>(
    cells: Vec<Cell>,
    tickets: impl IntoIterator<Item = &'a Ticket>,
    can_be_read: impl Fn(&Ticket) -> bool,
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
        let stage = stage(ticket, &can_be_read);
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
        if self.is_done || self.photos.is_empty() {
            *self = Self::default();
        }
        self.photos.extend(pending);
    }

    pub fn view<'a>(&self, stages: &'a [(Cell, Stage)], copying: usize) -> View<'a> {
        let is_ours = |(cell, _): &&(Cell, Stage)| self.photos.contains(&cell.sha256);
        let photos: Vec<_> = stages.iter().filter(is_ours).collect();
        let count = |wanted: fn(Stage) -> bool| photos.iter().filter(|p| wanted(p.1)).count();
        View {
            total: photos.len() + copying,
            copying,
            read: count(Stage::is_read),
            reading: count(|stage| stage == Stage::Reading),
            finding: count(|stage| stage == Stage::FindingPlace),
            finished: count(|stage| !stage.is_pending()),
            failed: count(|stage| stage == Stage::Failed),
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
    /// It is known what they show, or that this will not work.
    pub read: usize,
    pub reading: usize,
    pub finding: usize,
    /// Done or failed.
    pub finished: usize,
    pub failed: usize,
}

impl View<'_> {
    /// How much is read, and how much is finished, from 0 to 1.
    pub fn progress(&self) -> (f32, f32) {
        let share = |n: usize| n as f32 / self.total.max(1) as f32;
        (share(self.read), share(self.finished))
    }

    /// Added, and not looked at yet.
    pub fn queued(&self) -> usize {
        self.photos
            .iter()
            .filter(|(_, stage)| *stage == Stage::Queued)
            .count()
    }

    pub fn title(&self, is_offline: bool) -> String {
        if self.copying == self.total {
            return "Getting your photos…".into();
        }
        if is_offline {
            let left = self.total - self.finished;
            let wait = if left == 1 { "waits" } else { "wait" };
            return format!(
                "No connection, {} {wait}",
                crate::labels::count(left, "photo")
            );
        }
        let mut parts = Vec::new();
        if self.reading > 0 {
            parts.push(format!("Reading {}", self.reading));
        } else if self.finding > 0 {
            parts.push("Finding places".into());
        }
        let queued = self.queued() + self.copying;
        if queued > 0 {
            parts.push(format!("{queued} queued"));
        }
        parts.join(" · ")
    }

    /// The good news, once everything is finished.
    pub fn result(&self) -> String {
        if self.total == 0 {
            return "No photos added".into();
        }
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

    fn cell(sha256: &str) -> Cell {
        Cell {
            sha256: sha256.into(),
            captured_local: None,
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
        use Stage::{Done, Elsewhere, Failed, FindingPlace, Queued, Reading};
        let with = |sha256: &str, reading| Ticket {
            reading,
            ..on_server(sha256, TicketState::Working)
        };
        let mut broken = on_server("e", TicketState::Working);
        broken.stuck = true;
        let tickets = [
            with("b", ReadingState::Waiting),
            with("c", ReadingState::Reading),
            on_server("d", TicketState::NeedsReview),
            broken,
            with("f", ReadingState::Done),
        ];
        let cells = ["a", "b", "c", "d", "e", "f"].map(cell).to_vec();
        let all = |is_here: bool| -> Vec<_> {
            let stages = stages(cells.clone(), &tickets, |_| is_here);
            stages.into_iter().map(|stage| stage.1).collect()
        };
        assert_eq!(
            all(true),
            [Queued, Queued, Reading, Done, Failed, FindingPlace]
        );
        // Another phone reads them. Everything after that can be done here.
        assert_eq!(
            all(false),
            [Queued, Elsewhere, Elsewhere, Done, Failed, FindingPlace]
        );
    }

    #[test]
    fn a_batch_stays_together_until_it_is_done() {
        let photos = |stages: [Stage; 4]| -> Vec<_> {
            let names = ["old", "a", "b", "c"].iter().zip(stages);
            names.map(|(name, stage)| (cell(name), stage)).collect()
        };
        use Stage::{Done, Elsewhere, Failed, FindingPlace, Queued, Reading};
        let mut batch = Batch::default();
        // What another phone has to do is not on its way here.
        batch.update(&photos([Elsewhere, Done, Done, Done]), 0);
        assert!(!batch.is_done && batch.is_empty());

        // Three new ones, of which nothing is known at first.
        batch.update(&[], 3);
        assert_eq!(batch.view(&[], 3).title(false), "Getting your photos…");
        batch.update(&photos([Done, Queued, Queued, Queued]), 0);
        let now = photos([Done, Done, FindingPlace, Queued]);
        batch.update(&now, 0);
        assert!(!batch.is_done);
        let view = batch.view(&now, 0);
        assert_eq!((view.total, view.read, view.finished), (3, 2, 1));
        assert_eq!(view.progress(), (2.0 / 3.0, 1.0 / 3.0));
        assert_eq!(view.title(false), "Finding places · 1 queued");
        assert_eq!(view.title(true), "No connection, 2 photos wait");
        let now = photos([Done, Reading, Reading, Queued]);
        assert_eq!(batch.view(&now, 0).title(false), "Reading 2 · 1 queued");
        let now = photos([Done, Done, Done, FindingPlace]);
        assert_eq!(batch.view(&now, 0).title(false), "Finding places");
        assert_eq!(
            batch.view(&now, 0).title(true),
            "No connection, 1 photo waits"
        );

        let end = photos([Done, Done, Failed, Done]);
        batch.update(&end, 0);
        assert!(batch.is_done);
        assert_eq!(
            batch.view(&end, 0).result(),
            "2 photos ready, 1 could not be read"
        );

        // The next ones are a new batch.
        let more = photos([Reading, Done, Done, Done]);
        batch.update(&more, 0);
        assert_eq!(batch.view(&more, 0).total, 1);
        assert!(!batch.is_done);
    }
}
