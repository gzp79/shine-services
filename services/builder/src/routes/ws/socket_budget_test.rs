use super::*;
use shine_infra::sync::RateLimit;
use shine_test::test;
use std::time::Duration;

/// A rate that does not refill within a test.
const NO_REFILL: f64 = 0.001;

fn t0() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

fn budget(frames: RateLimit, subscribes: RateLimit, now: Instant) -> SocketBudget {
    budget_with(frames, subscribes, 100, now)
}

fn budget_with(frames: RateLimit, subscribes: RateLimit, violation_limit: u32, now: Instant) -> SocketBudget {
    SocketBudget::new_at(
        &SocketLimits {
            frames,
            subscribes,
            warn_at: 0.8,
            violation_limit,
        },
        now,
    )
}

fn checks(budget: &mut SocketBudget, now: Instant, kind: BudgetKind, count: usize) -> Vec<Verdict> {
    (0..count).map(|_| budget.check_at(now, kind)).collect()
}

#[test]
fn a_frame_over_the_burst_closes_the_socket() {
    let t0 = t0();
    let mut budget = budget(RateLimit::new(3, NO_REFILL), RateLimit::new(1, NO_REFILL), t0);
    let verdicts = checks(&mut budget, t0, BudgetKind::Command, 4);
    assert_eq!(verdicts[3], Verdict::Close(DisconnectReason::RateLimited));
    assert!(verdicts[..3]
        .iter()
        .all(|verdict| *verdict != Verdict::Close(DisconnectReason::RateLimited)));
}

#[test]
fn the_client_is_warned_once_when_the_bucket_is_nearly_used_up() {
    let t0 = t0();
    // 10 tokens: the warning comes with the 8th, when 80% are used up, and not again.
    let mut budget = budget(RateLimit::new(10, NO_REFILL), RateLimit::new(1, NO_REFILL), t0);
    let verdicts = checks(&mut budget, t0, BudgetKind::Command, 10);
    let allow = Verdict::Allow;
    assert_eq!(
        verdicts,
        [
            allow,
            allow,
            allow,
            allow,
            allow,
            allow,
            allow,
            Verdict::Warn,
            allow,
            allow
        ]
    );
    assert_eq!(
        budget.check_at(t0, BudgetKind::Command),
        Verdict::Close(DisconnectReason::RateLimited)
    );
}

#[test]
fn the_warning_is_armed_again_after_the_bucket_filled_back_over_half() {
    let t0 = t0();
    let mut budget = budget(RateLimit::new(10, 10.0), RateLimit::new(1, NO_REFILL), t0);
    assert!(checks(&mut budget, t0, BudgetKind::Command, 8).contains(&Verdict::Warn));
    // Not back over half yet: no second warning.
    let now = t0 + Duration::from_millis(200);
    assert_eq!(budget.check_at(now, BudgetKind::Command), Verdict::Allow);
    // Back to full, then used up again.
    let now = t0 + Duration::from_secs(5);
    assert!(checks(&mut budget, now, BudgetKind::Command, 8).contains(&Verdict::Warn));
}

#[test]
fn a_subscribe_over_its_burst_closes_the_socket_with_its_own_reason() {
    let t0 = t0();
    let mut budget = budget(RateLimit::new(10, NO_REFILL), RateLimit::new(1, NO_REFILL), t0);
    assert_eq!(budget.check_at(t0, BudgetKind::Subscribe), Verdict::Allow);
    assert_eq!(
        budget.check_at(t0, BudgetKind::Subscribe),
        Verdict::Close(DisconnectReason::SubscribeRateLimited)
    );
}

#[test]
fn a_subscribe_and_the_other_frames_draw_on_their_own_buckets() {
    let t0 = t0();
    let mut budget = budget(RateLimit::new(1, NO_REFILL), RateLimit::new(1, NO_REFILL), t0);
    assert_eq!(budget.check_at(t0, BudgetKind::Subscribe), Verdict::Allow);
    // The spent subscribe bucket does not touch the frame bucket.
    assert_ne!(
        budget.check_at(t0, BudgetKind::Command),
        Verdict::Close(DisconnectReason::RateLimited)
    );
}

#[test]
fn invalid_frames_close_the_socket_at_the_violation_limit() {
    let t0 = t0();
    let mut budget = budget_with(RateLimit::new(100, NO_REFILL), RateLimit::new(1, NO_REFILL), 3, t0);
    let verdicts = checks(&mut budget, t0, BudgetKind::Invalid, 3);
    assert_eq!(verdicts[2], Verdict::Close(DisconnectReason::InvalidFrames));
    assert!(verdicts[..2]
        .iter()
        .all(|verdict| !matches!(verdict, Verdict::Close(_))));
}

#[test]
fn a_valid_frame_forgives_an_invalid_one() {
    let t0 = t0();
    let mut budget = budget_with(RateLimit::new(1000, NO_REFILL), RateLimit::new(1, NO_REFILL), 3, t0);
    // An invalid frame now and then, between valid ones, never adds up.
    for _ in 0..50 {
        assert!(!matches!(budget.check_at(t0, BudgetKind::Invalid), Verdict::Close(_)));
        assert!(!matches!(budget.check_at(t0, BudgetKind::Command), Verdict::Close(_)));
    }
}

#[test]
fn invalid_frames_draw_frame_tokens_too() {
    let t0 = t0();
    let mut budget = budget_with(RateLimit::new(2, NO_REFILL), RateLimit::new(1, NO_REFILL), 100, t0);
    let verdicts = checks(&mut budget, t0, BudgetKind::Invalid, 3);
    assert_eq!(verdicts[2], Verdict::Close(DisconnectReason::RateLimited));
}
