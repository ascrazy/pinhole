//! The mapper's edits on OpenStreetMap, as far as the phone knows them.

use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::NaiveDate;
use pinhole_core::data::{Edit, EditDetail, EditSource, Edits};
use rune::Tx;
use rune_kit::NavigationStack;

use crate::{
    app::{Page, State},
    labels::{clock, day_name},
    map::View,
    worker::Command,
};

/// Older edits are fetched when the list ends this many points below the screen.
pub const AHEAD: f32 = 1200.0;
/// No line of the list is lower.
const LOWEST: f32 = 60.0;
/// Size of the map above an edit, together with the space beside it.
pub const MAP_HEIGHT: f32 = 190.0;
pub const MAP_SIDE: f32 = 16.0;

/// What the pages about edits want from the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    Newest,
    /// The next ones, from where the last answer ended.
    Before(String),
    /// What an edit changed.
    Detail(i64),
}

/// What became of a wish. An error is for people.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Edits(Result<Edits, String>),
    Detail(Result<Box<EditDetail>, String>),
}

/// A line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// The day of the edits below it.
    Day(String),
    /// By its place in the list of edits.
    Edit(usize),
    /// Older ones are on their way.
    More,
}

#[derive(Debug, Default)]
pub struct Log {
    /// Newest first.
    pub edits: Vec<Edit>,
    pub lines: Vec<Line>,
    /// Where the older ones start. None if there are none.
    next: Option<String>,
    /// Whether the server has said which edits there are.
    pub is_known: bool,
    /// The part of the list that is on its way.
    paging: Option<Wish>,
    /// Why the list does not go on.
    pub trouble: Option<String>,
    is_near_end: bool,
    details: HashMap<i64, Result<EditDetail, String>>,
}

impl Log {
    pub fn edit(&self, id: i64) -> Option<&Edit> {
        self.edits.iter().find(|edit| edit.id == id)
    }

    /// What an edit changed, or why nobody knows. None while it is on its way.
    pub fn detail(&self, id: i64) -> Option<Result<&EditDetail, &str>> {
        let detail = self.details.get(&id)?;
        Some(detail.as_ref().map_err(String::as_str))
    }

    /// Adds a part of the list, and returns how many of its edits are new here.
    fn add(&mut self, wish: &Wish, page: Edits) -> usize {
        let before = self.edits.len();
        let is_new = |all: &[Edit], edit: &Edit| all.iter().all(|known| known.id != edit.id);
        let has_gap = page.edits.iter().all(|edit| is_new(&self.edits, edit));
        if *wish == Wish::Newest && has_gap {
            // Others may be missing in between, so what was known before is of no use.
            self.edits = page.edits;
            self.next = page.next;
            return self.edits.len();
        }
        if *wish == Wish::Newest {
            let known = std::mem::replace(&mut self.edits, page.edits);
            for edit in known {
                if is_new(&self.edits, &edit) {
                    self.edits.push(edit);
                }
            }
        } else {
            for edit in page.edits {
                if is_new(&self.edits, &edit) {
                    self.edits.push(edit);
                }
            }
            self.next = page.next;
        }
        self.edits.len() - before
    }

    /// Puts the days between the edits.
    fn arrange(&mut self, today: NaiveDate) {
        self.lines.clear();
        let mut last = None;
        for (n, edit) in self.edits.iter().enumerate() {
            let day = clock(&edit.created_at).map(|time| time.date());
            if let Some(day) = day.filter(|day| last != Some(*day)) {
                self.lines.push(Line::Day(day_name(day, today)));
                last = Some(day);
            }
            self.lines.push(Line::Edit(n));
        }
        if self.next.is_some() {
            self.lines.push(Line::More);
        }
    }
}

/// The date on the phone.
pub fn today() -> NaiveDate {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = rune::LocalTime::at(now.unwrap_or_default().as_millis() as i64);
    NaiveDate::from_ymd_opt(now.year, now.month, now.day).unwrap_or_default()
}

impl State {
    pub fn open_edits(&mut self, tx: &mut Tx) {
        if *self.pages.top() == Page::Settings {
            self.notice = None;
            NavigationStack::push(&mut self.pages, Page::Edits, tx);
            self.refresh_edits();
        }
    }

    /// Asks for the newest ones. Those that are known stay on the screen.
    pub fn refresh_edits(&mut self) {
        self.log.trouble = None;
        self.log.paging = Some(Wish::Newest);
        self.ask_for_edits();
    }

    pub fn open_edit(&mut self, id: i64, tx: &mut Tx) {
        if *self.pages.top() == Page::Edits {
            self.notice = None;
            // Swiping an edit away leaves its menu open.
            self.menu = None;
            // It may have grown since, or OpenStreetMap may answer now.
            let count = self.log.edit(id).map(|edit| edit.change_count);
            self.log.details.retain(|known, detail| {
                let known_count = detail.as_ref().ok().map(|detail| detail.edit.change_count);
                *known != id || known_count.is_some() && known_count == count
            });
            NavigationStack::push(&mut self.pages, Page::Edit(id), tx);
            self.ask_for_edits();
        }
    }

    /// Opens the photo that an edit came from.
    pub fn open_source(&mut self, id: i64, tx: &mut Tx) {
        if *self.pages.top() != Page::Edit(id) {
            return;
        }
        let source = self.log.edit(id).and_then(|edit| edit.source.clone());
        if let Some(EditSource { walk_id, ticket_id }) = source {
            self.notice = None;
            // The phone may not know this walk yet, and then the photo follows.
            self.show_photo(walk_id, ticket_id, tx);
        }
    }

    /// Whether the open photo was reached from an edit, and not from its walk.
    pub fn is_from_edit(&self) -> bool {
        self.open_edit_id().is_some()
    }

    /// The edit that is on the screen, or below its photo.
    fn open_edit_id(&self) -> Option<i64> {
        self.pages.entries().iter().find_map(|page| match page {
            Page::Edit(id) => Some(*id),
            _ => None,
        })
    }

    /// Asks again what an edit changed.
    pub fn retry_edit(&mut self, id: i64) {
        self.log.details.remove(&id);
        self.ask_for_edits();
    }

    /// Goes on with the list after some trouble.
    pub fn retry_edits(&mut self) {
        self.log.trouble = None;
        if self.log.edits.is_empty() {
            self.refresh_edits();
        } else {
            self.want_older();
        }
    }

    /// Tells the worker everything that is wanted now. It forgets the rest.
    fn ask_for_edits(&self) {
        let open = self.open_edit_id();
        let open = open.filter(|id| !self.log.details.contains_key(id));
        let open = open.map(Wish::Detail);
        let wishes = open.into_iter().chain(self.log.paging.clone()).collect();
        self.send(Command::Edits(wishes));
    }

    /// The page is gone, so nobody waits for its content any more.
    pub fn left_edits(&mut self, page: &Page) {
        if *page == Page::Edits {
            self.log.paging = None;
        }
        self.ask_for_edits();
    }

    /// The list was scrolled close to its end, or away from it.
    pub fn reach_end(&mut self, is_near: bool) {
        self.log.is_near_end = is_near;
        self.want_older();
    }

    fn want_older(&mut self) {
        let log = &mut self.log;
        if !log.is_near_end || log.paging.is_some() || log.trouble.is_some() {
            return;
        }
        if let Some(next) = log.next.clone() {
            log.paging = Some(Wish::Before(next));
            self.ask_for_edits();
        }
    }

    /// The list as it was the last time.
    pub fn remember_edits(&mut self, page: Edits) {
        if self.log.edits.is_empty() && !self.log.is_known {
            self.log.add(&Wish::Newest, page);
            self.log.arrange(today());
        }
    }

    pub fn got_edits(&mut self, wish: Wish, answer: Answer) {
        let page = match answer {
            Answer::Detail(detail) => {
                if let Wish::Detail(id) = wish {
                    self.log.details.insert(id, detail.map(|detail| *detail));
                }
                return;
            }
            Answer::Edits(page) => page,
        };
        // After signing out or leaving the page, it may be about something else.
        if self.log.paging.as_ref() != Some(&wish) {
            return;
        }
        self.log.paging = None;
        match page {
            Ok(page) => {
                let added = self.log.add(&wish, page);
                self.log.is_known = true;
                // Only a change is reported. After a few new ones, the end can still be near.
                if added as f32 * LOWEST > AHEAD {
                    self.log.is_near_end = false;
                }
                self.log.arrange(today());
                self.want_older();
            }
            // What is on the screen is still good.
            Err(why) if wish == Wish::Newest && !self.log.edits.is_empty() => {
                self.notice = Some(why);
                self.want_older();
            }
            Err(why) => self.log.trouble = Some(why),
        }
    }

    /// The part of the map above an edit, on a page of this width.
    pub fn edit_map(edit: &Edit, width: f32) -> Option<(View, (f32, f32))> {
        let size = (width - 2.0 * MAP_SIDE, MAP_HEIGHT);
        let view = View::fitting(edit.bounds?, size);
        (size.0 > 0.0).then_some((view, size))
    }

    /// Shows the map of an edit on the whole screen.
    pub fn open_edit_map(&mut self, id: i64, tx: &mut Tx) {
        if *self.pages.top() == Page::Edit(id) {
            self.menu = None;
            // It is arranged as soon as its size is known.
            self.map_size = (0.0, 0.0);
            NavigationStack::push(&mut self.pages, Page::EditMap(id), tx);
        }
    }

    /// Shows all of the edit once the size of the large map is known. Later, the map stays where the
    /// mapper moved it. `covered` is the height of what floats at its top.
    pub fn size_edit_map(&mut self, id: i64, size: (f32, f32), covered: f32) {
        if *self.pages.top() != Page::EditMap(id) || self.map_size == size {
            return;
        }
        let is_new = self.map_size == (0.0, 0.0);
        self.map_size = size;
        let bounds = self.log.edit(id).and_then(|edit| edit.bounds);
        match bounds.filter(|_| is_new) {
            // As much stays free at the bottom, so that the middle is in the middle.
            Some(bounds) => {
                self.move_map(View::fitting(bounds, (size.0, size.1 - 2.0 * covered)));
            }
            None => self.want_tiles(),
        }
    }

    /// Fetches the map as soon as the size of the page is known.
    pub fn show_edit_map(&mut self, id: i64, width: f32) {
        if *self.pages.top() != Page::Edit(id) {
            return;
        }
        let edit = self.log.edit(id);
        if let Some((view, size)) = edit.and_then(|edit| Self::edit_map(edit, width)) {
            self.fetch_tiles(&view, size);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub mod tests {
    use pinhole_core::data::{Bounds, Deed, EditedObject, EditedTag};

    use super::*;

    pub fn edit(id: i64, day: u32) -> Edit {
        Edit {
            id,
            created_at: format!("2026-12-{day:02}T12:00:00Z"),
            comment: Some(format!("Edit {id}")),
            made_with: Some("Pinhole 0.1.60".into()),
            by_pinhole: true,
            change_count: 1,
            bounds: Some(Bounds {
                south: 52.0,
                west: 21.0,
                north: 52.0,
                east: 21.0,
            }),
            url: format!("https://osm.example/changeset/{id}"),
            source: None,
        }
    }

    pub fn page(ids: impl IntoIterator<Item = i64>, next: Option<&str>) -> Edits {
        Edits {
            edits: ids.into_iter().map(|id| edit(id, 20)).collect(),
            next: next.map(str::to_owned),
        }
    }

    pub fn detail(id: i64) -> EditDetail {
        let name = EditedTag {
            key: "name".into(),
            old: Some("Tea".into()),
            new: Some("Tea & Co".into()),
            old_hours: None,
            new_hours: None,
        };
        EditDetail {
            edit: edit(id, 20),
            objects: vec![EditedObject {
                object: "node/1".parse().unwrap(),
                deed: Deed::Changed,
                location: None,
                tags: [("name".to_owned(), "Tea & Co".to_owned())].into(),
                changes: vec![name],
                moved_m: None,
                reshaped: false,
            }],
            bare_points: 0,
            left_out: 0,
        }
    }

    fn ids(log: &Log) -> Vec<i64> {
        log.edits.iter().map(|edit| edit.id).collect()
    }

    #[test]
    fn parts_of_the_list_fit_together() {
        let mut log = Log::default();
        assert_eq!(log.add(&Wish::Newest, page([9, 8, 7], Some("a"))), 3);
        // The last one comes again.
        assert_eq!(
            log.add(&Wish::Before("a".into()), page([7, 6, 5], Some("b"))),
            2
        );
        assert_eq!(ids(&log), [9, 8, 7, 6, 5]);
        // New ones since then. The older ones and where they end stay known.
        assert_eq!(log.add(&Wish::Newest, page([11, 10, 9], Some("c"))), 2);
        assert_eq!(ids(&log), [11, 10, 9, 8, 7, 6, 5]);
        assert_eq!(log.next.as_deref(), Some("b"));
        // So many new ones that some are missing in between.
        log.add(&Wish::Newest, page([29, 28], Some("d")));
        assert_eq!((ids(&log), log.next.as_deref()), (vec![29, 28], Some("d")));
    }

    #[test]
    fn days_stand_between_the_edits() {
        let mut log = Log::default();
        let edits = vec![edit(4, 20), edit(3, 19), edit(2, 19), edit(1, 3)];
        let page = Edits {
            edits,
            next: Some("a".into()),
        };
        log.add(&Wish::Newest, page);
        log.arrange(NaiveDate::from_ymd_opt(2026, 12, 20).unwrap());
        let day = |words: &str| Line::Day(words.into());
        assert_eq!(
            log.lines,
            [
                day("Today"),
                Line::Edit(0),
                day("Yesterday"),
                Line::Edit(1),
                Line::Edit(2),
                day("Thursday, 3 December"),
                Line::Edit(3),
                Line::More,
            ]
        );
    }
}
