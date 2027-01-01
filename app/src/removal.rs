//! Taking a place off the map that is not there any more. It begins on the map of old places and not with a photo.

use pinhole_core::{
    data::{ObjectId, Ticket},
    places::Element,
    record::{Reader, Record, WITHOUT_PHOTO},
};
use rune::Tx;
use rune_kit::NavigationStack;

use crate::{
    app::{Ask, Held, Page, State, TIME_TO_UNDO},
    decisions::{Act, Decided},
    local::now_ms,
    outbox::new_id,
    review::name_of,
    worker::Command,
};

/// The place on the page about removing it.
#[derive(Debug, Clone, PartialEq)]
pub struct Removing {
    /// As the map had it when the page was opened.
    pub place: Element,
    /// The same with everything that goes away, in the form in which photos are checked.
    pub ticket: Ticket,
}

impl Removing {
    /// None if the place cannot be removed.
    fn new(place: Element) -> Option<Self> {
        let record = Record::removal(new_id(), place.clone(), now_ms()).ok()?;
        let ticket = record.view(Reader::None, false);
        Some(Self { place, ticket })
    }
}

/// The place that a decision takes off the map.
fn removed(decided: &Decided) -> Option<ObjectId> {
    match &decided.act {
        Act::RemovePlace(place) => Some(place.object),
        _ => None,
    }
}

impl State {
    /// A removal that the worker knows of and that is not on OpenStreetMap yet.
    pub fn removal_of(&self, object: ObjectId) -> Option<&Ticket> {
        let is_it = |ticket: &&Ticket| {
            let place = ticket.place.as_ref();
            place.and_then(|place| place.object) == Some(object)
        };
        self.removals.iter().find(is_it)
    }

    /// Whether the mapper has removed this place, and the map still has it.
    pub fn is_going(&self, object: ObjectId) -> bool {
        let held = self.held.iter().chain(&self.undoing).map(|held| &held.done);
        let mut decided = held.chain(&self.unsent);
        decided.any(|decided| removed(decided) == Some(object)) || self.removal_of(object).is_some()
    }

    /// Whether the last thing that the mapper can still take back is a removal.
    pub fn is_last_a_removal(&self) -> bool {
        let last = self.held.last();
        last.is_some_and(|held| removed(&held.done).is_some())
    }

    /// Shows what goes away, from the card of a place.
    pub fn open_removal(&mut self, object: ObjectId, tx: &mut Tx) {
        let place = self.survey.chosen().filter(|place| place.object == object);
        let Some(place) = place.map(crate::stale::Stale::element) else {
            return;
        };
        if *self.pages.top() == Page::Stale && !self.is_going(object) {
            self.show_removal(Removing::new(place), tx);
        }
    }

    fn show_removal(&mut self, removing: Option<Removing>, tx: &mut Tx) {
        if removing.is_none() {
            return;
        }
        self.notice = None;
        self.removing = removing;
        // A double tap on the button before it must not remove anything.
        self.shown.1 = None;
        NavigationStack::push(&mut self.pages, Page::Removal, tx);
    }

    pub(crate) fn left_removal(&mut self) {
        self.ask = None;
        // The map behind the place has taken the turn of the large one.
        self.want_tiles();
        self.want_stale();
    }

    /// Whether the page about this removal is on the screen.
    pub(crate) fn can_remove_place(&self, ticket_id: &str) -> bool {
        let removing = self.removing.as_ref();
        *self.pages.top() == Page::Removal
            && removing.is_some_and(|removing| removing.ticket.id == ticket_id)
    }

    /// Takes the place on the page off the map. As with a photo, it leads to signing in first, or explains once what
    /// publishing means.
    pub fn remove_place(&mut self, tx: &mut Tx) {
        let Some(removing) = self.removing.as_ref().filter(|_| self.has_been_seen(tx)) else {
            return;
        };
        let id = removing.ticket.id.clone();
        if !self.can_remove_place(&id) {
            return;
        }
        if !self.is_signed_in {
            self.ask(Ask::SignIn(id));
        } else if self.knows_publishing {
            self.finish_removal(tx);
        } else {
            self.ask(Ask::Publish(id));
        }
    }

    /// Saves it, and goes back to the map, where the mapper can take it back for a moment.
    pub(crate) fn finish_removal(&mut self, tx: &mut Tx) {
        let Some(Removing { place, ticket }) = self.removing.clone() else {
            return;
        };
        self.decided += 1;
        let done = Decided {
            id: new_id(),
            osm_id: self.osm_id,
            order: self.decided,
            walk_id: WITHOUT_PHOTO.into(),
            ticket_id: ticket.id.clone(),
            revision: ticket.revision,
            after: None,
            act: Act::RemovePlace(place),
        };
        self.send(Command::Hold(done.clone()));
        self.held.push(Held {
            done,
            before: ticket,
            since: None,
            left: TIME_TO_UNDO as u32,
        });
        self.survey.chosen = None;
        self.back(tx);
    }

    /// It will never be sent. This leads back to where the mapper removed it, if they are still on the map.
    pub(crate) fn removal_taken_back(&mut self, place: Element, ticket: Ticket, tx: &mut Tx) {
        if *self.pages.top() == Page::Stale {
            self.survey.chosen = Some(place.object);
            self.show_removal(Some(Removing { place, ticket }), tx);
        }
    }

    /// Takes back the removal of somebody who is not signed in any more.
    pub fn keep_place(&mut self, ticket_id: &str) {
        let Some(ticket) = self.removals.iter().find(|ticket| ticket.id == ticket_id) else {
            return;
        };
        let revision = ticket.revision;
        self.decided += 1;
        let decided = Decided {
            id: new_id(),
            osm_id: self.osm_id,
            order: self.decided,
            walk_id: WITHOUT_PHOTO.into(),
            ticket_id: ticket_id.to_owned(),
            revision,
            after: None,
            act: Act::TakeBack,
        };
        self.unsent.push(decided.clone());
        self.send(Command::Act(decided));
    }

    /// OpenStreetMap still has the place, so it gets its pin back. What is there now has to be asked again.
    pub(crate) fn not_removed(&mut self, place: &Element, why: &str) {
        self.notice = Some(format!(
            "{} is still on the map. {why}",
            name_of(&place.tags)
        ));
        self.survey.is_outdated(place.object);
        self.want_stale();
    }
}
