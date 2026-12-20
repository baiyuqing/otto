use super::*;

fn recall(message_id: &str, outcome: RecallOutcome) -> LiveRecall {
    LiveRecall {
        message_id: message_id.into(),
        outcome,
        records: Vec::new(),
        finished: false,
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
fn final_report_updates_the_same_row_and_distinguishes_missing_decisions() {
    use otto_agent::memory::live::MemoryUse;

    let mut lookup = recall("user", RecallOutcome::Returned(3));
    lookup.records = ["a", "b", "c"]
        .map(|id| MemoryUse {
            id: id.into(),
            used: None,
        })
        .into();
    let mut entries = Vec::new();
    apply(&mut entries, lookup.clone());
    finish_pending(&mut entries);
    let render = |entry: &Entry| {
        lines(entry.recall.as_ref().unwrap(), 90)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(render(&entries[0]).contains("a · Not reported"));
    lookup.finished = true;
    lookup.records[0].used = Some(true);
    lookup.records[1].used = Some(false);
    apply(&mut entries, lookup);
    assert_eq!(entries.len(), 1);
    let text = render(&entries[0]);
    assert!(text.contains("a · Used (assistant reported)"));
    assert!(text.contains("b · Not used (assistant reported)"));
    assert!(text.contains("c · Not reported"));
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

/// Before the turn finishes, a record without a decision is still awaiting the
/// assistant's report; only a finished lookup says "Not reported".
#[test]
fn an_unfinished_lookup_shows_undecided_records_as_awaiting_report() {
    use otto_agent::memory::live::MemoryUse;

    let mut lookup = recall("user", RecallOutcome::Returned(2));
    lookup.records = vec![
        MemoryUse {
            id: "a".into(),
            used: None,
        },
        MemoryUse {
            id: "b".into(),
            used: Some(true),
        },
    ];
    let rendered = |lookup: &LiveRecall| {
        lines(lookup, 90)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rendered(&lookup),
        [
            "·Memory lookup",
            " Plugin returned 2 memories",
            "   a · Awaiting report",
            "   b · Used (assistant reported)",
        ]
    );
    lookup.finished = true;
    assert_eq!(rendered(&lookup)[2], "   a · Not reported");
}
