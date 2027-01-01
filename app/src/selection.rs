//! Photos of the open list that the mapper has selected, to do the same with all of them.

use std::collections::BTreeSet;

use pinhole_core::data::{Ticket, TicketState};
use rune::{Haptic, ImpactStrength, LiveRegion, Tx};

use crate::{
    app::{Ask, State},
    decisions::Act,
    review::{Tab, can_remove, to_check},
};

impl State {
    /// While this is true, a tap on a photo selects it instead of opening it.
    pub fn is_selecting(&self) -> bool {
        !self.selected.is_empty()
    }

    /// Whether something can be done with this photo. Not while it is read or on its way to the map.
    pub fn can_select(&self, ticket: &Ticket) -> bool {
        can_remove(ticket) || ticket.stuck || self.is_elsewhere(ticket)
    }

    fn selected_tickets(&self) -> impl Iterator<Item = &Ticket> {
        self.all_tickets()
            .filter(|ticket| self.selected.contains(&ticket.id))
    }

    /// Whether all selected photos can be skipped, and not only some of them.
    pub fn can_skip_selected(&self) -> bool {
        self.is_selecting() && self.selected_tickets().all(to_check)
    }

    /// Whether what was published of all selected photos stays on the map without them.
    pub fn is_selection_on_map(&self) -> bool {
        let is_own = |ticket: &Ticket| !ticket.is_example;
        let is_sent = |ticket: &Ticket| ticket.state == TicketState::Sent;
        self.selected_tickets().all(is_sent) && self.selected_tickets().any(is_own)
    }

    /// A long tap on a photo begins the selection with it.
    pub fn hold_photo(&mut self, ticket_id: &str, tx: &mut Tx) {
        if !self.selected.contains(ticket_id) {
            tx.haptic(Haptic::Impact(ImpactStrength::Medium));
            self.toggle(ticket_id, tx);
        }
    }

    /// A tap on a photo in the grid.
    pub fn tap_in_grid(&mut self, ticket_id: &str, tx: &mut Tx) {
        if self.is_selecting() {
            self.toggle(ticket_id, tx);
        } else {
            self.open_photo(ticket_id.to_owned(), tx);
        }
    }

    fn toggle(&mut self, ticket_id: &str, tx: &mut Tx) {
        if !self.selected.remove(ticket_id) {
            let ticket = self.any_ticket(ticket_id);
            if !ticket.is_some_and(|ticket| self.can_select(ticket)) {
                return;
            }
            self.selected.insert(ticket_id.to_owned());
        }
        tx.announce(
            format!("{} selected", self.selected.len()),
            LiveRegion::Polite,
        );
    }

    /// News can take away what was selected, or move it to another list.
    pub(crate) fn tidy_selection(&mut self) {
        if !self.is_selecting() {
            return;
        }
        let kept: BTreeSet<_> = self
            .selected_tickets()
            .filter(|ticket| Tab::of(ticket) == self.tab && self.can_select(ticket))
            .map(|ticket| ticket.id.clone())
            .collect();
        self.selected = kept;
    }

    pub fn skip_selected(&mut self) {
        if self.can_skip_selected() {
            self.put_selected_away(&Act::Skip);
        }
    }

    /// Asks before it deletes them.
    pub fn remove_selected(&mut self) {
        if self.is_selecting() {
            self.ask(Ask::RemoveSelected);
        }
    }

    pub(crate) fn put_selected_away(&mut self, act: &Act) {
        for ticket_id in std::mem::take(&mut self.selected) {
            self.put_away(&ticket_id, act);
        }
    }
}
