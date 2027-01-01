//! What the home screen lists: the photos of all walks, by day.
//!
//! Walks still exist, because photos that were added together are compared with the map together. The mapper does not see them.

use std::collections::HashSet;

use chrono::NaiveDate;
use pinhole_core::{
    data::{Outcome, Ticket},
    record::{EXAMPLE, WITHOUT_PHOTO},
};

use crate::{
    ai::Ai,
    app::State,
    batch::{Stage, stage},
    labels::{day_name, day_of},
    review::{Tab, captured, rank, reason, sort_newest_first, title, to_check},
    worker::Command,
};

/// How many small photos stay in memory, at about 1 MB each.
const KEPT: usize = 120;

/// A photo in the grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub sha256: String,
    /// Whether there is nothing to show of it on this phone.
    pub is_missing: bool,
    /// None as long as the phone knows nothing about it.
    pub ticket_id: Option<String>,
    pub stage: Stage,
    /// The mapper is done with it, but it could not be sent.
    pub is_unsent: bool,
    /// Whose AI read it.
    pub read_by: Option<Ai>,
    pub is_example: bool,
}

/// A line of the home screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Day {
        key: String,
        name: String,
        photos: usize,
    },
    Shots {
        key: String,
        shots: Vec<Shot>,
    },
}

impl Line {
    pub fn key(&self) -> &str {
        match self {
            Self::Day { key, .. } | Self::Shots { key, .. } => key,
        }
    }
}

/// What the grid needs to know before it is put into lines.
struct Found<'a> {
    captured: Option<&'a str>,
    shot: Shot,
}

impl State {
    /// All photo tickets, in no order. Map drafts stay on the map.
    pub fn all_tickets(&self) -> impl Iterator<Item = &Ticket> {
        self.details
            .values()
            .filter(|detail| detail.walk.id != WITHOUT_PHOTO)
            .flat_map(|detail| &detail.tickets)
    }

    /// The tickets of all walks, in the order of the lists.
    pub fn sorted_tickets(&self) -> Vec<&Ticket> {
        let mut all: Vec<_> = self.all_tickets().collect();
        sort_newest_first(&mut all);
        all
    }

    /// Whether the example is in the inbox, and can be seen there.
    pub fn shows_example(&self) -> bool {
        let is_open = |ticket: &Ticket| ticket.is_example && Tab::of(ticket) == Tab::Inbox;
        self.local.iter().any(|photo| photo.walk_id == EXAMPLE) || self.all_tickets().any(is_open)
    }

    /// Whether the example is here, or about to be.
    pub fn has_example(&self) -> bool {
        self.picked.contains_key(EXAMPLE)
            || self.local.iter().any(|photo| photo.walk_id == EXAMPLE)
            || self.all_tickets().any(|ticket| ticket.is_example)
    }

    /// Whether there is any photo of the mapper.
    pub fn has_own_photos(&self) -> bool {
        self.picked.keys().any(|walk_id| walk_id != EXAMPLE)
            || self.local.iter().any(|photo| photo.walk_id != EXAMPLE)
            || self.all_tickets().any(|ticket| !ticket.is_example)
    }

    /// Whether nothing but the example can be on its way. It needs no connection, and is done in a moment.
    pub fn is_only_example(&self) -> bool {
        let is_own = |ticket: &Ticket| {
            let stage = stage(Some(ticket), |ticket| self.can_read(ticket));
            !ticket.is_example && (stage.is_pending() || stage == Stage::Paused)
        };
        self.has_example()
            && self.picked.keys().all(|walk_id| walk_id == EXAMPLE)
            && self.local.iter().all(|photo| photo.walk_id == EXAMPLE)
            && !self.all_tickets().any(is_own)
    }

    /// How many photos wait for the mapper.
    pub fn left_to_check(&self) -> usize {
        self.all_tickets().filter(|ticket| to_check(ticket)).count()
    }

    /// The number of a list. In the inbox, only what the mapper can do something about counts, so it
    /// does not promise more while photos are still being read.
    pub fn number_in(&self, tab: Tab) -> usize {
        let counts = |ticket: &&Ticket| {
            Tab::of(ticket) == tab && (tab != Tab::Inbox || to_check(ticket) || ticket.stuck)
        };
        self.all_tickets().filter(counts).count()
    }

    /// Whether something that the mapper is done with could not be sent.
    pub fn has_unsent(&self) -> bool {
        self.all_tickets()
            .any(|ticket| ticket.outcome() == Outcome::NotSent)
    }

    fn found(&self, tab: Tab) -> Vec<Found<'_>> {
        let tickets = self.sorted_tickets().into_iter();
        let mut all: Vec<_> = tickets
            .filter(|ticket| Tab::of(ticket) == tab)
            .filter_map(|ticket| {
                let photo = ticket.photos.first()?;
                let stage = stage(Some(ticket), |ticket| self.can_read(ticket));
                let shot = Shot {
                    sha256: photo.sha256.clone(),
                    is_missing: !self.has_picture(photo),
                    ticket_id: Some(ticket.id.clone()),
                    stage,
                    is_unsent: ticket.outcome() == Outcome::NotSent,
                    read_by: photo
                        .read_by
                        .as_deref()
                        .filter(|_| !ticket.is_example)
                        .map(Ai::of_model),
                    is_example: ticket.is_example,
                };
                Some(Found {
                    captured: captured(ticket),
                    shot,
                })
            })
            .collect();
        if tab == Tab::Inbox && !self.local.is_empty() {
            let photos = self.all_tickets().flat_map(|ticket| &ticket.photos);
            let known: HashSet<_> = photos.map(|photo| photo.sha256.as_str()).collect();
            let new = self
                .local
                .iter()
                .filter(|photo| !known.contains(photo.sha256.as_str()));
            all.extend(new.map(|photo| Found {
                captured: photo.captured_local.as_deref(),
                shot: Shot {
                    sha256: photo.sha256.clone(),
                    is_missing: false,
                    ticket_id: None,
                    stage: Stage::Queued,
                    is_unsent: false,
                    read_by: None,
                    is_example: photo.walk_id == EXAMPLE,
                },
            }));
            // As in `sort_newest_first`. The time and the hash of a photo stay the same from picking it to
            // its result, so it keeps its place.
            fn place<'a>(found: &'a Found) -> impl Ord + 'a {
                let Shot {
                    sha256, ticket_id, ..
                } = &found.shot;
                (rank(found.captured), sha256, ticket_id)
            }
            all.sort_by(|a, b| place(a).cmp(&place(b)));
        }
        all
    }

    /// What a photo in the grid shows, for screen readers. Only for those on the screen, because it takes
    /// a while to find out for thousands of them.
    pub fn words_of(&self, shot: &Shot) -> String {
        let ticket = shot.ticket_id.as_deref().and_then(|id| self.any_ticket(id));
        let Some(ticket) = ticket else {
            let what = if shot.is_example {
                "Example photo"
            } else {
                "Photo"
            };
            return format!("{what}, {}", shot.stage.words());
        };
        let about = match shot.stage {
            Stage::Paused => format!("{}, {}", shot.stage.words(), reason(ticket)),
            Stage::Done | Stage::Failed => reason(ticket),
            stage => stage.words().into(),
        };
        let by = match shot.read_by {
            Some(ai) if shot.stage == Stage::Done => format!(", read by {}", ai.name()),
            _ if shot.is_example => ", example".into(),
            _ => String::new(),
        };
        let picture = if shot.is_missing && shot.stage != Stage::Elsewhere {
            ", without its picture"
        } else {
            ""
        };
        format!("{}, {about}{by}{picture}", title(ticket))
    }

    /// A list in lines of `columns` photos, below the days.
    pub fn lines(&self, tab: Tab, columns: usize, today: NaiveDate) -> Vec<Line> {
        let mut lines = Vec::new();
        let all = self.found(tab);
        // As text, because there can be thousands of photos.
        fn day<'a>(found: &Found<'a>) -> Option<&'a str> {
            found.captured?.split('T').next()
        }
        for photos in all.chunk_by(|a, b| day(a) == day(b)) {
            let day = photos.first().and_then(|found| day_of(found.captured?));
            let id = day.map_or_else(|| "unknown".into(), |day| day.to_string());
            lines.push(Line::Day {
                key: format!("day-{id}"),
                name: day.map_or_else(|| "Without a date".into(), |day| day_name(day, today)),
                photos: photos.len(),
            });
            for (n, shots) in photos.chunks(columns.max(1)).enumerate() {
                lines.push(Line::Shots {
                    key: format!("shots-{id}-{n}"),
                    shots: shots.iter().map(|found| found.shot.clone()).collect(),
                });
            }
        }
        lines
    }

    /// Gets small photos that are on the screen or will be soon, by their hashes. Those that were not
    /// there for the longest time make room for them.
    pub fn want_thumbnails(&mut self, photos: impl IntoIterator<Item = String>) {
        let mut missing = Vec::new();
        for sha256 in photos {
            self.recent.retain(|known| *known != sha256);
            self.recent.push(sha256.clone());
            if !self.thumbnails.contains_key(&sha256) && self.asked.insert(sha256.clone()) {
                missing.push(sha256);
            }
        }
        if !missing.is_empty() {
            self.send(Command::Thumbnails(missing));
        }
    }

    /// The small copy of a ticket's photo.
    pub fn want_thumbnail_of(&mut self, ticket_id: &str) {
        let ticket = self.any_ticket(ticket_id);
        let photo = ticket.and_then(|ticket| ticket.photos.first());
        let photo = photo.map(|photo| photo.sha256.clone());
        self.want_thumbnails(photo);
    }

    pub fn put_thumbnail(&mut self, sha256: String, image: rune::Image) {
        self.asked.remove(&sha256);
        if !self.recent.contains(&sha256) {
            // Nobody has seen it yet, so it is the first to go.
            self.recent.insert(0, sha256.clone());
        }
        self.thumbnails.insert(sha256, image);
        while self.recent.len() > KEPT {
            let oldest = self.recent.remove(0);
            self.thumbnails.remove(&oldest);
        }
    }
}
