//! The ticket workflow from docs/backend-plan.md, section 3.
//!
//! [`transition`] is the only place that decides what may happen to a ticket. Commands and
//! workers call it, then store the result.

use super::text_enum;

text_enum!(State {
    NeedsLocation = "needs_location",
    Matching = "matching",
    NeedsSelection = "needs_selection",
    Preparing = "preparing",
    NeedsReview = "needs_review",
    Approved = "approved",
    Closed = "closed",
});

text_enum!(Resolution {
    Unmatched = "unmatched",
    Skipped = "skipped",
    NoChanges = "no_changes",
    ReplacementSuspected = "replacement_suspected",
    /// The mapper made the approved edit in another OSM editor.
    AppliedManually = "applied_manually",
});

text_enum!(JobKind {
    SearchNearby = "search_nearby",
    FetchObject = "fetch_object",
    Extract = "extract",
});

text_enum!(JobStatus {
    Queued = "queued",
    Running = "running",
    Succeeded = "succeeded",
    Failed = "failed",
    Cancelled = "cancelled",
});

/// What the rules need to know about a ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    pub state: State,
    pub has_location: bool,
    pub has_search: bool,
    pub has_target: bool,
    pub has_snapshot: bool,
    pub has_active_proposal: bool,
    pub has_live_approval: bool,
    /// Set if the latest job failed for good.
    pub failed_job: Option<JobKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    SetLocation,
    ExpandRadius,
    SearchSucceeded,
    Select,
    ObjectRead,
    /// The object was read again to update an existing proposal.
    ObjectRefreshed,
    ExtractionSucceeded,
    /// Review with what we have, for example after extraction failed.
    ReviewNow,
    Refresh,
    Approve,
    Withdraw,
    Close(Resolution),
    Reopen,
    Retry,
}

impl Trigger {
    pub const fn name(self) -> &'static str {
        match self {
            Self::SetLocation => "set_location",
            Self::ExpandRadius => "expand_radius",
            Self::SearchSucceeded => "search_succeeded",
            Self::Select => "select",
            Self::ObjectRead => "object_read",
            Self::ObjectRefreshed => "object_refreshed",
            Self::ExtractionSucceeded => "extraction_succeeded",
            Self::ReviewNow => "review",
            Self::Refresh => "refresh",
            Self::Approve => "approve",
            Self::Withdraw => "withdraw",
            Self::Close(_) => "close",
            Self::Reopen => "reopen",
            Self::Retry => "retry",
        }
    }
}

/// What must change with the state, in the same transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    pub to: State,
    /// Makes results of earlier work stale. The live job, if any, must be cancelled.
    pub new_generation: bool,
    pub forget_search: bool,
    pub forget_target: bool,
    pub forget_snapshot: bool,
    pub supersede_proposal: bool,
    pub enqueue: Option<JobKind>,
}

impl Transition {
    const fn to(to: State) -> Self {
        Self {
            to,
            new_generation: false,
            forget_search: false,
            forget_target: false,
            forget_snapshot: false,
            supersede_proposal: false,
            enqueue: None,
        }
    }

    const fn restart(to: State) -> Self {
        Self {
            new_generation: true,
            ..Self::to(to)
        }
    }

    const fn enqueue(self, kind: JobKind) -> Self {
        Self {
            enqueue: Some(kind),
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Rejection {
    #[error("cannot {} a ticket that is {from}", .trigger.name())]
    NotAllowed { from: State, trigger: Trigger },
    #[error("there is no proposal and no current object to review")]
    NothingToReview,
}

/// The state of a new ticket.
pub const fn initial(has_location: bool) -> Transition {
    if has_location {
        Transition::to(State::Matching).enqueue(JobKind::SearchNearby)
    } else {
        Transition::to(State::NeedsLocation)
    }
}

pub fn transition(facts: &Facts, trigger: Trigger) -> Result<Transition, Rejection> {
    use State::{
        Approved, Closed, Matching, NeedsLocation, NeedsReview, NeedsSelection, Preparing,
    };

    Ok(match (facts.state, trigger) {
        (
            NeedsLocation | Matching | NeedsSelection | Preparing | NeedsReview,
            Trigger::SetLocation,
        ) => Transition {
            forget_search: true,
            forget_target: true,
            forget_snapshot: true,
            supersede_proposal: true,
            ..Transition::restart(Matching).enqueue(JobKind::SearchNearby)
        },
        (Matching | NeedsSelection, Trigger::ExpandRadius) => {
            Transition::restart(Matching).enqueue(JobKind::SearchNearby)
        }
        (Matching, Trigger::SearchSucceeded) => Transition::to(NeedsSelection),
        (Matching | NeedsSelection | Preparing | NeedsReview, Trigger::Select) => Transition {
            forget_snapshot: true,
            supersede_proposal: true,
            ..Transition::restart(Preparing).enqueue(JobKind::FetchObject)
        },
        (Preparing, Trigger::ObjectRead) => Transition::to(Preparing).enqueue(JobKind::Extract),
        (Preparing, Trigger::ObjectRefreshed | Trigger::ExtractionSucceeded) => {
            Transition::to(NeedsReview)
        }
        (Preparing, Trigger::ReviewNow) => {
            if !facts.has_active_proposal && !facts.has_snapshot {
                return Err(Rejection::NothingToReview);
            }
            Transition::restart(NeedsReview)
        }
        (NeedsReview, Trigger::Refresh) => {
            Transition::restart(Preparing).enqueue(JobKind::FetchObject)
        }
        (NeedsReview, Trigger::Approve) => Transition::to(Approved),
        (Approved, Trigger::Withdraw) => Transition::to(NeedsReview),
        (Approved, Trigger::Close(Resolution::AppliedManually)) => Transition::to(Closed),
        (
            NeedsLocation | Matching | NeedsSelection | Preparing | NeedsReview,
            Trigger::Close(
                Resolution::Unmatched
                | Resolution::Skipped
                | Resolution::NoChanges
                | Resolution::ReplacementSuspected,
            ),
        ) => Transition::restart(Closed),
        (Closed, Trigger::Reopen) => reopen(facts),
        (Matching | Preparing, Trigger::Retry) => match facts.failed_job {
            Some(kind) => Transition::to(facts.state).enqueue(kind),
            None => return Err(not_allowed(facts, trigger)),
        },
        _ => return Err(not_allowed(facts, trigger)),
    })
}

const fn not_allowed(facts: &Facts, trigger: Trigger) -> Rejection {
    Rejection::NotAllowed {
        from: facts.state,
        trigger,
    }
}

/// Returns to the furthest point that still has what it needs.
const fn reopen(facts: &Facts) -> Transition {
    if facts.has_live_approval {
        Transition::restart(State::Approved)
    } else if facts.has_active_proposal {
        Transition::restart(State::NeedsReview)
    } else if facts.has_target {
        Transition::restart(State::Preparing).enqueue(JobKind::FetchObject)
    } else if facts.has_search {
        Transition::restart(State::NeedsSelection)
    } else if facts.has_location {
        Transition::restart(State::Matching).enqueue(JobKind::SearchNearby)
    } else {
        Transition::restart(State::NeedsLocation)
    }
}

text_enum!(
    /// What the user can do next. It lists only actions that have an endpoint.
    Action {
        SetLocation = "location",
        Close = "close",
        Reopen = "reopen",
    }
);

pub fn allowed_actions(facts: &Facts) -> Vec<Action> {
    let allowed = |trigger| transition(facts, trigger).is_ok();
    Action::ALL
        .iter()
        .copied()
        .filter(|action| match action {
            Action::SetLocation => allowed(Trigger::SetLocation),
            Action::Close => Resolution::ALL
                .iter()
                .any(|&resolution| allowed(Trigger::Close(resolution))),
            Action::Reopen => allowed(Trigger::Reopen),
        })
        .collect()
}

text_enum!(Activity {
    Idle = "idle",
    Working = "working",
    Retrying = "retrying",
    Failed = "failed",
});

/// Whether work is going on, from the ticket's latest job.
pub const fn activity(state: State, latest_job: Option<(JobStatus, i64)>) -> Activity {
    // Elsewhere the ticket waits for the user, and an old failure no longer matters.
    if !matches!(state, State::Matching | State::Preparing) {
        return Activity::Idle;
    }
    match latest_job {
        Some((JobStatus::Queued, attempts)) if attempts > 0 => Activity::Retrying,
        Some((JobStatus::Queued | JobStatus::Running, _)) => Activity::Working,
        Some((JobStatus::Failed, _)) => Activity::Failed,
        Some((JobStatus::Succeeded | JobStatus::Cancelled, _)) | None => Activity::Idle,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use State::*;

    fn triggers() -> Vec<Trigger> {
        let mut all = vec![
            Trigger::SetLocation,
            Trigger::ExpandRadius,
            Trigger::SearchSucceeded,
            Trigger::Select,
            Trigger::ObjectRead,
            Trigger::ObjectRefreshed,
            Trigger::ExtractionSucceeded,
            Trigger::ReviewNow,
            Trigger::Refresh,
            Trigger::Approve,
            Trigger::Withdraw,
            Trigger::Reopen,
            Trigger::Retry,
        ];
        all.extend(Resolution::ALL.iter().map(|&r| Trigger::Close(r)));
        all
    }

    /// Every combination the database constraints allow.
    fn possible_facts() -> Vec<Facts> {
        let mut all = Vec::new();
        for &state in State::ALL {
            for bits in 0..64_u8 {
                let bit = |n: u8| bits & (1 << n) != 0;
                for failed_job in [None, Some(JobKind::SearchNearby), Some(JobKind::Extract)] {
                    let facts = Facts {
                        state,
                        has_location: bit(0),
                        has_search: bit(1),
                        has_target: bit(2),
                        has_snapshot: bit(3),
                        has_active_proposal: bit(4),
                        has_live_approval: bit(5),
                        failed_job,
                    };
                    if consistent(&facts) {
                        all.push(facts);
                    }
                }
            }
        }
        all
    }

    fn consistent(f: &Facts) -> bool {
        let state = match f.state {
            NeedsLocation => !f.has_location,
            Matching | NeedsSelection => f.has_location,
            Preparing | NeedsReview | Approved => f.has_target,
            Closed => true,
        };
        state
            && (!f.has_search || f.has_location)
            && (!f.has_snapshot || f.has_target)
            && (!f.has_active_proposal || f.has_snapshot)
            && (!f.has_live_approval || f.has_snapshot)
            && !(f.has_live_approval && f.has_active_proposal)
            && (f.has_live_approval == (f.state == Approved) || f.state == Closed)
    }

    /// The table in the plan, written out separately from the implementation.
    fn planned(facts: &Facts, trigger: Trigger) -> bool {
        let from: &[State] = match trigger {
            Trigger::SetLocation => &[
                NeedsLocation,
                Matching,
                NeedsSelection,
                Preparing,
                NeedsReview,
            ],
            Trigger::ExpandRadius => &[Matching, NeedsSelection],
            Trigger::SearchSucceeded => &[Matching],
            Trigger::Select => &[Matching, NeedsSelection, Preparing, NeedsReview],
            Trigger::ObjectRead | Trigger::ObjectRefreshed | Trigger::ExtractionSucceeded => {
                &[Preparing]
            }
            Trigger::ReviewNow => {
                return facts.state == Preparing
                    && (facts.has_active_proposal || facts.has_snapshot);
            }
            Trigger::Refresh | Trigger::Approve => &[NeedsReview],
            Trigger::Withdraw | Trigger::Close(Resolution::AppliedManually) => &[Approved],
            Trigger::Close(_) => &[
                NeedsLocation,
                Matching,
                NeedsSelection,
                Preparing,
                NeedsReview,
            ],
            Trigger::Reopen => &[Closed],
            Trigger::Retry => {
                return matches!(facts.state, Matching | Preparing) && facts.failed_job.is_some();
            }
        };
        from.contains(&facts.state)
    }

    #[test]
    fn every_state_and_trigger_matches_the_plan() {
        for facts in possible_facts() {
            for trigger in triggers() {
                let result = transition(&facts, trigger);
                assert_eq!(
                    result.is_ok(),
                    planned(&facts, trigger),
                    "{trigger:?} on {facts:?}"
                );
            }
        }
    }

    #[test]
    fn a_transition_never_leaves_an_impossible_ticket() {
        for before in possible_facts() {
            for trigger in triggers() {
                let Ok(change) = transition(&before, trigger) else {
                    continue;
                };
                let mut after = before;
                after.state = change.to;
                after.has_search &= !change.forget_search;
                after.has_target &= !change.forget_target;
                after.has_snapshot &= !change.forget_snapshot;
                after.has_active_proposal &= !change.supersede_proposal;
                // What the caller supplies together with the trigger.
                match trigger {
                    Trigger::SetLocation => after.has_location = true,
                    Trigger::SearchSucceeded => after.has_search = true,
                    Trigger::Select => after.has_target = true,
                    Trigger::ObjectRead | Trigger::ObjectRefreshed => after.has_snapshot = true,
                    Trigger::Approve => {
                        after.has_snapshot = true;
                        after.has_active_proposal = false;
                        after.has_live_approval = true;
                    }
                    Trigger::Withdraw => {
                        after.has_active_proposal = true;
                        after.has_live_approval = false;
                    }
                    _ => {}
                }
                assert!(
                    consistent(&after),
                    "{trigger:?}: {before:?} became {after:?}"
                );
            }
        }
    }

    #[test]
    fn work_is_queued_exactly_when_the_ticket_waits_for_a_worker() {
        for facts in possible_facts() {
            for trigger in triggers() {
                if let Ok(change) = transition(&facts, trigger) {
                    assert_eq!(
                        change.enqueue.is_some(),
                        matches!(change.to, Matching | Preparing),
                        "{trigger:?} on {facts:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn user_changes_upstream_make_running_work_stale() {
        for facts in possible_facts() {
            for trigger in [
                Trigger::SetLocation,
                Trigger::ExpandRadius,
                Trigger::Select,
                Trigger::ReviewNow,
                Trigger::Refresh,
                Trigger::Close(Resolution::Skipped),
                Trigger::Reopen,
            ] {
                if let Ok(change) = transition(&facts, trigger) {
                    assert!(change.new_generation, "{trigger:?}");
                }
            }
        }
    }

    #[test]
    fn a_skipped_review_can_be_picked_up_again() {
        let review = Facts {
            state: NeedsReview,
            has_location: true,
            has_search: true,
            has_target: true,
            has_snapshot: true,
            has_active_proposal: true,
            has_live_approval: false,
            failed_job: None,
        };
        let closed = transition(&review, Trigger::Close(Resolution::Skipped)).unwrap();
        assert!(!closed.supersede_proposal);
        let reopened = transition(
            &Facts {
                state: Closed,
                ..review
            },
            Trigger::Reopen,
        );
        assert_eq!(reopened.unwrap().to, NeedsReview);
    }

    #[test]
    fn an_old_failure_is_hidden_once_the_user_moves_on() {
        let failed = Some((JobStatus::Failed, 5));
        assert_eq!(activity(Preparing, failed), Activity::Failed);
        assert_eq!(activity(NeedsReview, failed), Activity::Idle);
        assert_eq!(
            activity(Matching, Some((JobStatus::Queued, 0))),
            Activity::Working
        );
        assert_eq!(
            activity(Matching, Some((JobStatus::Queued, 2))),
            Activity::Retrying
        );
    }
}
