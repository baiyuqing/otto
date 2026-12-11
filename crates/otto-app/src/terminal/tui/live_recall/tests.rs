use super::*;
use otto_core::agent::memory::live::RecallRow;

fn recall(message_id: &str, outcome: RecallOutcome) -> LiveRecall {
    LiveRecall {
        message_id: message_id.into(),
        outcome,
    }
}

#[test]
fn recall_outcomes_are_distinct_and_opaque_rows_are_counted() {
    for (outcome, expected) in [
        (RecallOutcome::NotRun, "Recall not run"),
        (RecallOutcome::Failed, "Recall failed"),
        (RecallOutcome::Returned(vec![]), "No memories returned"),
        (
            RecallOutcome::Returned(vec![
                RecallRow {
                    standing: true,
                    text: None,
                },
                RecallRow {
                    standing: false,
                    text: None,
                },
            ]),
            "Standing (1)",
        ),
    ] {
        let rendered = lines(&recall("user", outcome), true, 90)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("Memory recall (not proof of send)"));
        assert!(rendered.contains(expected));
        if expected == "Standing (1)" {
            assert!(rendered.contains("Returned (1)"));
            assert_eq!(rendered.matches("Record details unavailable").count(), 2);
        }
    }
}

#[test]
fn same_session_refresh_keeps_one_projection_at_its_message_not_its_text() {
    let user = |id: &str| Entry {
        id: format!("history-{id}"),
        user_message_id: id.into(),
        raw: "same words".into(),
        ..Entry::default()
    };
    let mut previous = vec![user("first"), user("second")];
    apply(&mut previous, recall("second", RecallOutcome::NotRun));
    apply(&mut previous, recall("second", RecallOutcome::NotRun));
    let mut reloaded = vec![user("first"), user("second"), user("following")];
    assert_eq!(reloaded.iter().filter(|e| e.recall.is_some()).count(), 0);
    retain(&mut reloaded, &previous);
    assert_eq!(reloaded[2].id, "live-recall:second");
    assert_eq!(reloaded.len(), 4);
    let mut another_history = vec![user("first")];
    retain(&mut another_history, &previous);
    assert_eq!(another_history.len(), 1);
}
