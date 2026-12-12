use super::*;

fn recall(message_id: &str, outcome: RecallOutcome) -> LiveRecall {
    LiveRecall {
        message_id: message_id.into(),
        outcome,
    }
}

#[test]
fn recall_outcomes_are_distinct_and_a_result_shows_its_count() {
    for (outcome, expected) in [
        (RecallOutcome::NotRun, "Recall not run"),
        (RecallOutcome::Failed, "Recall failed"),
        (RecallOutcome::Returned(0), "No memories returned"),
        (RecallOutcome::Returned(2), "Returned (2)"),
    ] {
        let rendered = lines(&recall("user", outcome), 90)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("Memory recall (not proof of send)"));
        assert!(rendered.contains(expected), "{rendered}");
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
