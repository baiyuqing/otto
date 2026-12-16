use super::*;

#[test]
fn tool_outcomes_distinguish_success_retryable_failure_and_unknown_effect() {
    use EffectCertainty::*;
    use OperationDisposition::*;
    assert_eq!(
        tool_outcome("ok", false, Succeeded, Completed),
        Outcome::Succeeded {
            result: "ok".into()
        }
    );
    assert_eq!(
        tool_outcome("bad input", true, Error, NotStarted),
        Outcome::Failed {
            message: "bad input".into()
        }
    );
    assert_eq!(
        tool_outcome("HTTP 503 from upstream", true, Error, KnownNoEffect),
        Outcome::Errored {
            message: "HTTP 503 from upstream".into(),
            transient: true
        }
    );
    assert_eq!(
        tool_outcome("slow", true, DeadlineExceeded, NotStarted),
        Outcome::Errored {
            message: "slow".into(),
            transient: true
        }
    );
    assert!(matches!(
        tool_outcome("lost", true, Interrupted, Unknown),
        Outcome::Interrupted { .. }
    ));
}
