//! Risk rules: allow, ask a person to review, or deny a transfer. Every
//! decision comes with its reasons.

use std::time::Duration;

/// What we do with a transfer. They're ordered: when rules disagree, the
/// strongest one wins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Decision {
    #[default]
    Allow,
    Review,
    Deny,
}

impl Decision {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Review => "review",
            Self::Deny => "deny",
        }
    }
}

impl std::fmt::Display for Decision {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A user's recent transfers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recent {
    /// In the count window.
    pub count: i64,
    /// In the amount window, in US cents.
    pub amount: i64,
}

/// What we know about a transfer when we decide.
#[derive(Clone, Debug)]
pub struct Signals {
    /// In US cents, whatever the currency.
    pub amount: i64,
    /// The sender's recent transfers, this one included.
    pub recent: Recent,
    /// Redis didn't answer.
    pub recent_unknown: bool,
    /// The receiving wallet can't be paid.
    pub receiver_frozen: bool,
    /// Since the receiving wallet was opened.
    pub receiver_age: Duration,
    /// The sender has paid this wallet before.
    pub paid_before: bool,
}

/// A rule looks at a transfer's signals, and asks for a decision.
pub struct Check {
    /// The reason it gives: stable, so we can count it.
    pub name: &'static str,
    pub decision: Decision,
    pub matches: Box<dyn Fn(&Signals) -> bool + Send + Sync>,
}

impl Check {
    pub fn evaluate(&self, signals: &Signals) -> (Decision, Option<&'static str>) {
        if (self.matches)(signals) {
            (self.decision, Some(self.name))
        } else {
            (Decision::Allow, None)
        }
    }
}

/// The engine's answer: the strongest decision any rule asked for, and every
/// reason, in the order the rules ran.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Assessment {
    pub decision: Decision,
    pub reasons: Vec<String>,
}

/// An engine runs rules, in order.
pub struct Engine {
    rules: Vec<Check>,
}

impl Engine {
    pub fn new(rules: Vec<Check>) -> Self {
        Self { rules }
    }

    /// Runs every rule, even after a Deny: a record of everything that was
    /// wrong is worth more than the microseconds we'd save.
    pub fn evaluate(&self, signals: &Signals) -> Assessment {
        let mut assessment = Assessment::default();
        for rule in &self.rules {
            let (decision, reason) = rule.evaluate(signals);
            if decision != Decision::Allow {
                assessment.decision = assessment.decision.max(decision);
                if let Some(reason) = reason {
                    assessment.reasons.push(reason.to_owned());
                }
            }
        }
        assessment
    }
}

/// The rules' thresholds, with amounts in US cents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Transfers per `count_window`: one more is denied.
    pub max_count: i64,
    pub count_window: Duration,
    /// Sent per `amount_window`: more needs a review.
    pub max_amount: i64,
    pub amount_window: Duration,
    /// One transfer this big needs a review.
    pub review_above: i64,
    /// The most a new wallet, or a new recipient, gets without one.
    pub first_time_above: i64,
    /// A wallet younger than this is new.
    pub new_wallet_age: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_count: 5,
            count_window: Duration::from_secs(10 * 60),
            max_amount: 200_000,
            amount_window: Duration::from_secs(24 * 60 * 60),
            review_above: 100_000,
            first_time_above: 25_000,
            new_wallet_age: Duration::from_secs(24 * 60 * 60),
        }
    }
}

/// Our rules, in the order they run, with thresholds from `limits`.
pub fn rules(limits: Limits) -> Vec<Check> {
    vec![
        Check {
            name: "receiver_frozen",
            decision: Decision::Deny,
            matches: Box::new(|s| s.receiver_frozen),
        },
        Check {
            name: "velocity_count",
            decision: Decision::Deny,
            matches: Box::new(move |s| s.recent.count > limits.max_count),
        },
        Check {
            name: "velocity_amount",
            decision: Decision::Review,
            matches: Box::new(move |s| s.recent.amount > limits.max_amount),
        },
        Check {
            name: "velocity_unknown",
            decision: Decision::Review,
            matches: Box::new(|s| s.recent_unknown),
        },
        Check {
            name: "large_amount",
            decision: Decision::Review,
            matches: Box::new(move |s| s.amount >= limits.review_above),
        },
        Check {
            name: "new_wallet",
            decision: Decision::Review,
            matches: Box::new(move |s| {
                s.receiver_age < limits.new_wallet_age && s.amount > limits.first_time_above
            }),
        },
        Check {
            name: "new_recipient",
            decision: Decision::Review,
            matches: Box::new(move |s| !s.paid_before && s.amount > limits.first_time_above),
        },
    ]
}
