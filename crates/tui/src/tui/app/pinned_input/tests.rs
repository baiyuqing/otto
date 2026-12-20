//! Held rows of inputs that left the queue: lookup by input id, settling by
//! outcome, clearing, and the transcript entry of a delivered input.

use super::*;

fn held(inputs: &PinnedInputs) -> Vec<(InputPhase, Option<String>, String)> {
    inputs
        .rows(&QueuedInput::default())
        .into_iter()
        .map(|row| (row.phase, row.input_id, row.text))
        .collect()
}

#[test]
fn contains_matches_the_input_id_of_a_held_row_in_any_phase() {
    let mut inputs = PinnedInputs::default();
    assert!(!inputs.contains("in-1"));
    inputs.start_sending("in-1".into(), "发送中".into());
    inputs.settle("in-2", "不确定", SendOutcome::Uncertain);
    assert!(inputs.contains("in-1"));
    assert!(inputs.contains("in-2"));
    assert!(!inputs.contains("in-3"));
}

#[test]
fn a_sending_row_ends_with_its_delivered_or_requeued_outcome() {
    let mut inputs = PinnedInputs::default();
    inputs.start_sending("in-1".into(), "一".into());
    inputs.start_sending("in-2".into(), "二".into());
    assert_eq!(
        inputs.settle("in-1", "一", SendOutcome::Delivered),
        Some("一".into())
    );
    assert_eq!(inputs.settle("in-2", "二", SendOutcome::Requeued), None);
    assert!(held(&inputs).is_empty());
}

/// An uncertain row stays until `/recover` or a user message with its id;
/// a later turn outcome for the same id is not such evidence.
#[test]
fn delivered_or_requeued_outcomes_leave_an_uncertain_row_in_place() {
    let mut inputs = PinnedInputs::default();
    inputs.start_sending("in-0".into(), "另一条".into());
    inputs.settle("in-1", "未确认", SendOutcome::Uncertain);
    assert_eq!(
        inputs.settle("in-1", "未确认", SendOutcome::Delivered),
        None
    );
    assert_eq!(inputs.settle("in-1", "未确认", SendOutcome::Requeued), None);
    assert_eq!(
        held(&inputs),
        vec![
            (InputPhase::Uncertain, Some("in-1".into()), "未确认".into()),
            (InputPhase::Sending, Some("in-0".into()), "另一条".into()),
        ]
    );
}

#[test]
fn clear_removes_rows_in_every_phase() {
    let mut inputs = PinnedInputs::default();
    inputs.start_sending("in-1".into(), "sending".into());
    inputs.settle("in-2", "uncertain", SendOutcome::Uncertain);
    inputs.clear();
    assert!(held(&inputs).is_empty());
    assert!(!inputs.contains("in-1"));
}

#[test]
fn a_delivered_input_is_appended_once_after_the_existing_entries() {
    let remote = Remote::offline(Vec::new());
    let mut app = App::new(&Backend::Attach(&remote));
    app.push_system("earlier notice");
    for _ in 0..2 {
        app.append_delivered_input("in-1", "交付的输入".into(), "[in-1] tui / delivered".into());
    }
    assert_eq!(app.entries.len(), 2);
    let entry = &app.entries[1];
    assert_eq!(entry.id, "input-in-1");
    assert_eq!(entry.input_id, "in-1");
    assert_eq!(entry.kind, Some(EntryKind::User));
    assert_eq!(entry.raw, "交付的输入");
    assert_eq!(entry.input_label, "[in-1] tui / delivered");
}
