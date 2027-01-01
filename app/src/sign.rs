//! What an open photo says about the AI: whether it is read, when it will be, or what the mapper can do about it.

use pinhole_core::data::{ReadingState, Ticket, TicketState, Turn};

use crate::{
    ai::Ai,
    app::State,
    chatgpt::Stop,
    review::{is_by_hand, to_check},
    screens::until,
};

/// Why the AI that the mapper uses reads nothing for now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pause {
    /// The free photos of Pinhole AI. They do not renew.
    UsedUp,
    /// The mapper's own plan.
    Plan(Stop),
    /// The service does not work, and why.
    Trouble(String),
}

/// What a photo says. Only the first ones can be tapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sign {
    /// The mapper checks it by hand, and can ask for an AI.
    Offer,
    /// The AI gave it up.
    Failed,
    /// It has to wait, or will not be read. A tap says why.
    Paused(Pause),
    Activating,
    NoConnection,
    InLine,
    Next,
    Reading,
    FindingPlace,
    ReadBy(Ai),
    /// It is a part of the app, and so is what it says.
    Example,
}

impl Sign {
    pub fn is_button(&self) -> bool {
        matches!(self, Self::Offer | Self::Failed | Self::Paused(_))
    }

    pub fn words(&self) -> String {
        let words = match self {
            Self::Offer => "Let an AI read this",
            Self::Failed => "Not read · Try again",
            Self::Paused(Pause::UsedUp) => "Not read · No free photos",
            Self::Paused(Pause::Plan(stop @ Stop::Limit { .. })) => {
                return until(*stop).map_or_else(
                    || "Waits for ChatGPT".into(),
                    |time| format!("Waits until {time}"),
                );
            }
            Self::Paused(Pause::Plan(Stop::Ended)) => "Not read · Signed out of ChatGPT",
            Self::Paused(Pause::Plan(_)) => "Not read · ChatGPT is not available",
            Self::Paused(Pause::Trouble(_)) => "Waits for the AI service",
            Self::Activating => "Activating…",
            Self::NoConnection => "Waits for a connection",
            Self::InLine => "In line",
            Self::Next => "Next in line",
            Self::Reading => "Reading…",
            Self::FindingPlace => "Finding its place…",
            Self::Example => "Example photo",
            Self::ReadBy(ai) => return format!("Read by {}", ai.name()),
        };
        words.into()
    }
}

impl State {
    /// Why no photo is read for now. None if there is no AI at all, or nothing is wrong with it.
    pub fn pause(&self) -> Option<Pause> {
        let trouble = || self.ai_trouble.clone().map(Pause::Trouble);
        match self.used_ai()? {
            Ai::ChatGpt => {
                let stop = self.plan.plan.as_ref().and_then(|plan| plan.stop);
                stop.map(Pause::Plan).or_else(trouble)
            }
            Ai::Pinhole => {
                let is_used_up = |device: &pinhole_protocol::Device| device.photos_left == 0;
                trouble().or_else(|| {
                    let device = self.device.as_ref();
                    device.is_some_and(is_used_up).then_some(Pause::UsedUp)
                })
            }
        }
    }

    pub fn sign(&self, ticket: &Ticket) -> Option<Sign> {
        let is_working = ticket.state == TicketState::Working;
        if !is_working && !to_check(ticket) {
            return None;
        }
        match (ticket.reading, ticket.turn) {
            // The page says it.
            _ if is_working && ticket.stuck => None,
            (ReadingState::Reading, _) => Some(Sign::Reading),
            (ReadingState::Done, _) if is_working => Some(Sign::FindingPlace),
            (ReadingState::Done, _) if ticket.is_example => Some(Sign::Example),
            (ReadingState::Done, _) => {
                let model = ticket.photos.first()?.read_by.as_deref()?;
                Some(Sign::ReadBy(Ai::of_model(model)))
            }
            // The news about why can come a moment later.
            (_, Turn::Paused) => Some(self.pause().map_or(Sign::InLine, Sign::Paused)),
            (_, Turn::Next | Turn::InLine) if self.offline.is_some() && !ticket.is_example => {
                Some(Sign::NoConnection)
            }
            (_, Turn::Next) => Some(Sign::Next),
            (_, Turn::InLine) => Some(Sign::InLine),
            (reading, Turn::None) => {
                if !is_by_hand(ticket) || !self.can_read(ticket) {
                    return None;
                }
                Some(match self.pause() {
                    _ if self.is_activating => Sign::Activating,
                    // It would wait without an end.
                    Some(Pause::UsedUp) => Sign::Paused(Pause::UsedUp),
                    _ if reading == ReadingState::Failed => Sign::Failed,
                    _ => Sign::Offer,
                })
            }
        }
    }

    /// The same for the photo on the screen.
    pub(crate) fn open_sign(&self) -> Option<Sign> {
        let crate::app::Page::Photo { ticket_id, .. } = self.page() else {
            return None;
        };
        self.sign(self.any_ticket(ticket_id)?)
    }
}
