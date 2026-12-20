//! `ProgressPolicy::is_disabled` and `ProgressGuard::policy`.

use super::*;

#[test]
fn a_policy_with_one_condition_enabled_is_not_disabled() {
    let only_failures = ProgressPolicy {
        repeated_calls: 0,
        consecutive_failures: 3,
    };
    let only_repeats = ProgressPolicy {
        repeated_calls: 3,
        consecutive_failures: 0,
    };
    assert!(!only_failures.is_disabled());
    assert!(!only_repeats.is_disabled());

    // Each of them still stops a turn under its remaining condition.
    let mut guard = ProgressGuard::new(only_failures);
    assert_eq!(guard.observe("read", r#"{"path":"a"}"#, true), None);
    assert_eq!(guard.observe("grep", r#"{"pattern":"b"}"#, true), None);
    let stall = guard.observe("find", r#"{"pattern":"c"}"#, true).unwrap();
    assert_eq!(stall.kind, StallKind::RepeatedFailure);
    let mut guard = ProgressGuard::new(only_repeats);
    for _ in 0..2 {
        assert_eq!(guard.observe("read", r#"{"path":"a"}"#, false), None);
    }
    let stall = guard.observe("read", r#"{"path":"a"}"#, false).unwrap();
    assert_eq!(stall.kind, StallKind::RepeatedCall);
}

#[test]
fn the_guard_reports_the_policy_it_was_built_with() {
    for policy in [
        ProgressPolicy {
            repeated_calls: 3,
            consecutive_failures: 5,
        },
        ProgressPolicy {
            repeated_calls: 0,
            consecutive_failures: 1,
        },
        ProgressPolicy::disabled(),
    ] {
        assert_ne!(policy, ProgressPolicy::default());
        assert_eq!(ProgressGuard::new(policy).policy(), policy);
    }
    assert_eq!(ProgressGuard::default().policy(), ProgressPolicy::default());
}
