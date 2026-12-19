use crate::{models::messages::DisconnectReason, routes::ws::ws_config::SocketLimits};
use shine_infra::sync::TokenBucket;
use std::time::Instant;

/// What a frame of the client is, and so what it costs from the budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetKind {
    /// A request: a frame token, cheap and the bulk of the traffic.
    Command,
    /// A subscribe, the expensive request: a subscribe token.
    Subscribe,
    /// Not a request (text that does not parse, binary): a frame token, and a violation.
    Invalid,
}

/// What to do with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Handle it.
    Allow,
    /// Handle it, and tell the client that its frame budget is nearly used up.
    Warn,
    /// Drop the socket for the reason; the frame is not handled and not answered.
    Close(DisconnectReason),
}

const REARM_FILL: f64 = 0.5;

/// The budget of one socket.
pub struct SocketBudget {
    frames: TokenBucket,
    subscribes: TokenBucket,
    warn_fill: f64,
    warned: bool,
    violations: u32,
    violation_limit: u32,
}

impl SocketBudget {
    pub fn new(limits: &SocketLimits) -> Self {
        Self::new_at(limits, Instant::now())
    }

    pub fn new_at(limits: &SocketLimits, now: Instant) -> Self {
        Self {
            frames: TokenBucket::new(limits.frames, now),
            subscribes: TokenBucket::new(limits.subscribes, now),
            warn_fill: 1.0 - limits.warn_at,
            warned: false,
            violations: 0,
            violation_limit: limits.violation_limit,
        }
    }

    pub fn check(&mut self, kind: BudgetKind) -> Verdict {
        self.check_at(Instant::now(), kind)
    }

    /// Like [`check`](Self::check) with the time given, for tests.
    pub fn check_at(&mut self, now: Instant, kind: BudgetKind) -> Verdict {
        match kind {
            BudgetKind::Subscribe => {
                if self.subscribes.try_acquire_at(now) {
                    Verdict::Allow
                } else {
                    Verdict::Close(DisconnectReason::SubscribeRateLimited)
                }
            }
            BudgetKind::Command => {
                let verdict = self.charge_frame(now);
                // A valid frame forgives one invalid one.
                self.violations = self.violations.saturating_sub(1);
                verdict
            }
            BudgetKind::Invalid => {
                let verdict = self.charge_frame(now);
                self.violations += 1;
                match verdict {
                    Verdict::Close(_) => verdict,
                    _ if self.violations >= self.violation_limit => Verdict::Close(DisconnectReason::InvalidFrames),
                    _ => verdict,
                }
            }
        }
    }

    fn charge_frame(&mut self, now: Instant) -> Verdict {
        const EPS: f64 = 1e-9;

        if !self.frames.try_acquire_at(now) {
            return Verdict::Close(DisconnectReason::RateLimited);
        }
        let fill = self.frames.get_fill_at(now);
        if self.warned {
            self.warned = fill < REARM_FILL;
            Verdict::Allow
        } else if fill <= self.warn_fill + EPS {
            self.warned = true;
            Verdict::Warn
        } else {
            Verdict::Allow
        }
    }
}

#[cfg(test)]
#[path = "socket_budget_test.rs"]
mod socket_budget_test;
