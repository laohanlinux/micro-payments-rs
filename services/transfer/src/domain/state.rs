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

    /// Reports whether a transfer in `self` may move to `next`.
    pub fn can_become(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Pending,
                Self::FundsHeld | Self::InReview | Self::Failed
            ) | (Self::InReview, Self::FundsHeld | Self::Compensating)
                | (Self::FundsHeld, Self::Completed | Self::Compensating)
                | (Self::Compensating, Self::Reversed)
        )
    }

    /// Reports whether the saga is over.
    pub fn is_final(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Reversed)
    }
}

impl std::fmt::Display for State {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}
