use std::sync::Mutex;

use super::*;

#[test]
fn kinds_have_stable_names_and_keys() {
    let cases = [
        (BudgetKind::Tokens, "tokens", "[agent.budget].max_tokens"),
        (BudgetKind::Steps, "steps", "[agent.budget].max_steps"),
        (
            BudgetKind::Duration,
            "duration",
            "[agent.budget].max_duration",
        ),
    ];
    for (kind, name, key) in cases {
        assert_eq!(kind.as_str(), name);
        assert_eq!(kind.key(), key);
    }
}

fn exceeded(kind: BudgetKind, used: u64, limit: u64) -> String {
    Exceeded {
        kind,
        limit: NonZeroU64::new(limit).expect("non-zero limit"),
        used,
    }
    .to_string()
}

#[test]
fn exceeded_text_matches_the_documented_examples() {
    // docs/manual/limits.md, "What you see", without the `budget exceeded: `
    // prefix that `AgentError::BudgetExceeded` adds.
    assert_eq!(
        exceeded(BudgetKind::Tokens, 4_200_311, 4_200_000),
        "4200311 of 4200000 tokens used in this turn ([agent.budget].max_tokens)"
    );
    assert_eq!(
        exceeded(BudgetKind::Steps, 54, 54),
        "54 of 54 provider steps used in this turn ([agent.budget].max_steps)"
    );
    assert_eq!(
        exceeded(BudgetKind::Duration, 2401, 2400),
        "2401 of 2400 seconds of active time used by this root turn ([agent.budget].max_duration)"
    );
}

/// Records each `begin_pause` and `end_pause` call in order.
#[derive(Debug, Default)]
struct Recorder(Mutex<Vec<&'static str>>);

impl HolderControl for Recorder {
    fn begin_pause(&self) {
        self.0.lock().unwrap().push("begin");
    }
    fn end_pause(&self) {
        self.0.lock().unwrap().push("end");
    }
}

#[test]
fn a_user_pause_begins_on_creation_and_ends_on_drop() {
    let recorder = Arc::new(Recorder::default());
    let handle = HolderHandle::new(recorder.clone());
    let pause = handle.pause_for_user();
    assert_eq!(*recorder.0.lock().unwrap(), ["begin"]);
    drop(pause);
    assert_eq!(*recorder.0.lock().unwrap(), ["begin", "end"]);
}
