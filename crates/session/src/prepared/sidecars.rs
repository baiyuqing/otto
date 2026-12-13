//! The sidecars of a session that archiving removes instead of moving.

use std::path::Path;

use crate::fsops;

/// Removes the reminder, inbox, input, follow-up and turn sidecars of the
/// archived session file at `candidate_path`, and its event log directory
/// `<id>.events` in `directory`, the pinned session directory that holds
/// `basename` (`<id>.jsonl` or `<id>.jsonl.ottoenc`). Best effort: the
/// session file has already moved, so there is no state to roll back to.
pub(super) fn remove_archived_sidecars(
    candidate_path: &Path,
    directory: &fsops::Dir,
    basename: &str,
) {
    for suffix in [
        "reminders.json",
        "inbox.json",
        "inputs.json",
        "followups.json",
        "turns.json",
    ] {
        let _ = std::fs::remove_file(crate::transcript_sidecar_path(candidate_path, suffix));
    }
    if let Some(stem) = crate::transcript_stem(basename) {
        let _ = fsops::remove_tree_at_no_follow(directory, &format!("{stem}.events"));
    }
}
