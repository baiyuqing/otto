//! The batching advisory: which `edit` arguments count as a single
//! replacement, and the bound of 128 tracked files per turn.

use super::*;

const ADVICE: &str = "\nBatching advice: several single replacements were applied to this file. \
    Collect the remaining known changes and apply one non-overlapping edits batch; \
    use a checked script for repetitive cross-file changes. This edit succeeded.";

/// A single replacement in `path`.
fn single(path: &str) -> String {
    format!(r#"{{"path":"{path}","old_text":"x","new_text":"y"}}"#)
}

#[test]
fn arguments_without_a_non_empty_old_text_are_not_single_replacements() {
    let mut guard = ProgressGuard::default();
    for arguments in [
        r#"{"path":"a.rs","old_text":"","new_text":"y"}"#,
        r#"{"path":"a.rs","new_text":"y"}"#,
        r#"{"path":"a.rs","edits":[],"old_text":""}"#,
        r#"{"path":"a.rs","old_text":7,"new_text":"y"}"#,
    ] {
        for _ in 0..3 {
            assert_eq!(
                guard.edit_advice("edit", arguments, false),
                None,
                "{arguments}"
            );
        }
    }
    // None of them started a streak: the third real single replacement gets the advice.
    let replacement = single("a.rs");
    assert_eq!(guard.edit_advice("edit", &replacement, false), None);
    assert_eq!(guard.edit_advice("edit", &replacement, false), None);
    assert_eq!(guard.edit_advice("edit", &replacement, false), Some(ADVICE));
}

#[test]
fn advisory_tracking_is_bounded_to_128_files_per_turn() {
    let mut guard = ProgressGuard::default();
    for index in 0..127 {
        let replacement = single(&format!("f{index}.rs"));
        assert_eq!(guard.edit_advice("edit", &replacement, false), None);
    }
    // The 128th file is tracked: its third single replacement gets the advice.
    let last = single("f127.rs");
    assert_eq!(guard.edit_advice("edit", &last, false), None);
    assert_eq!(guard.edit_advice("edit", &last, false), None);
    assert_eq!(guard.edit_advice("edit", &last, false), Some(ADVICE));
    assert_eq!(guard.edits.len(), 128);

    // A 129th file is not tracked: no advice however many replacements it gets.
    let untracked = single("f128.rs");
    for _ in 0..5 {
        assert_eq!(guard.edit_advice("edit", &untracked, false), None);
    }
    assert_eq!(guard.edits.len(), 128);

    // A file tracked before the bound keeps counting: f0.rs had one, two more
    // single replacements give the advice.
    let first = single("f0.rs");
    assert_eq!(guard.edit_advice("edit", &first, false), None);
    assert_eq!(guard.edit_advice("edit", &first, false), Some(ADVICE));
}
