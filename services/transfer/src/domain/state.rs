//! Where a transfer is in its saga.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Accepted: nothing has moved yet.
    Pending,
    /// Held, until a person decides, or time runs out.
    InReview,
    /// The money left the sender, into a hold.
    FundsHeld,
    /// The receiver has it.
    Completed,
    /// A later step failed: giving the hold back.
    Compensating,
    /// Refused before anything moved.
    Failed,
    /// The hold went back to the sender.
    Reversed,
}

/// What a saga step does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Hold,
    Capture,
    Release,
    TimedOut,
}

/// One row of the saga transition table: what a live state's step does, and
/// where it may move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub from: State,
    /// The step's name in `transfer_steps`.
    pub name: &'static str,
    pub action: Action,
    /// Where the step lands on success; for `in_review`, on approval.
    pub next: Option<State>,
    /// Where risk screening sends the transfer before its step runs.
    pub review: Option<State>,
    /// Where a rejection (or review timeout) lands.
    pub rejected: Option<State>,
}

impl Transition {
    /// Reports whether this row allows moving to `next`.
    pub fn can_become(&self, next: State) -> bool {
        [self.next, self.review, self.rejected]
            .into_iter()
            .flatten()
            .any(|target| target == next)
    }
}

/// The one table that drives the saga: the action each live state runs, and
/// every state it may move to. Final states have no row.
pub const TRANSITIONS: [Transition; 4] = [
    Transition {
        from: State::Pending,
        name: "hold",
        action: Action::Hold,
        next: Some(State::FundsHeld),
        review: Some(State::InReview),
        rejected: Some(State::Failed),
    },
    Transition {
        from: State::InReview,
        name: "review",
        action: Action::TimedOut,
        next: Some(State::FundsHeld),
        review: None,
        rejected: Some(State::Compensating),
    },
    Transition {
        from: State::FundsHeld,
        name: "capture",
        action: Action::Capture,
        next: Some(State::Completed),
        review: None,
        rejected: Some(State::Compensating),
    },
    Transition {
        from: State::Compensating,
        name: "release",
        action: Action::Release,
        next: Some(State::Reversed),
        review: None,
        rejected: None,
    },
];

impl State {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InReview => "in_review",
            Self::FundsHeld => "funds_held",
            Self::Completed => "completed",
            Self::Compensating => "compensating",
            Self::Failed => "failed",
            Self::Reversed => "reversed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "pending" => Self::Pending,
            "in_review" => Self::InReview,
            "funds_held" => Self::FundsHeld,
            "completed" => Self::Completed,
            "compensating" => Self::Compensating,
            "failed" => Self::Failed,
            "reversed" => Self::Reversed,
            _ => return None,
        })
    }

    /// The transition table row for `self`; `None` when the saga is over.
    pub fn transition(self) -> Option<&'static Transition> {
        TRANSITIONS
            .iter()
            .find(|transition| transition.from == self)
    }

    /// Reports whether a transfer in `self` may move to `next`.
    pub fn can_become(self, next: Self) -> bool {
        self.transition()
            .is_some_and(|transition| transition.can_become(next))
    }

    /// Reports whether the saga is over: final states have no transition row.
    pub fn is_final(self) -> bool {
        self.transition().is_none()
    }
}

impl std::fmt::Display for State {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}
