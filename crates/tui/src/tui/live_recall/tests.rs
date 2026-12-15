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
        (RecallOutcome::NotRun, "Lookup skipped"),
        (RecallOutcome::Failed, "Lookup failed"),
        (RecallOutcome::Returned(0), "No memories found"),
        (RecallOutcome::Returned(1), "Plugin returned 1 memory"),
        (RecallOutcome::Returned(2), "Plugin returned 2 memories"),
    ] {
        let has_memories = matches!(&outcome, RecallOutcome::Returned(count) if *count > 0);
        let rendered = lines(&recall("user", outcome), 90)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("Memory lookup"));
        assert!(rendered.contains(expected), "{rendered}");
        assert_eq!(rendered.contains("/context → Last sent"), has_memories);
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
