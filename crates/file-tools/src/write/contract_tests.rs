//! Tests that pin the `write` schema, the exact diff text, the size limits of
//! the diff preview and the stat failure path of `write_file_atomic`.

use super::*;
use otto_tool::testutil::{run, workspace};
use std::os::unix::fs::PermissionsExt;

/// The recorded wire-format schemas that `otto-controller` also pins.
const RECORDED_DEFINITIONS: &str =
    include_str!("../../../controller/tests/testdata/tool_definitions.jsonl");

fn recorded(name: &str) -> serde_json::Value {
    RECORDED_DEFINITIONS
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("one JSON object"))
        .find(|value| value["name"] == name)
        .expect("the golden file records the tool")
}

#[test]
fn the_write_schema_matches_the_recorded_wire_format() {
    let expected = recorded("write");
    assert_eq!(serde_json::to_value(write_definition()).unwrap(), expected);

    let root = tempfile::tempdir().unwrap();
    let tool = WriteTool::new(workspace(root.path()));
    assert_eq!(serde_json::to_value(tool.definition()).unwrap(), expected);
}

#[test]
fn identical_or_empty_content_reports_no_textual_changes() {
    assert_eq!(
        replacement_diff(Some("same\n"), "same\n"),
        "(no textual changes)"
    );
    assert_eq!(replacement_diff(None, ""), "(no textual changes)");
    assert_eq!(replacement_diff(Some(""), ""), "(no textual changes)");
}

/// One changed line in a ten-line file gives a unified-diff hunk with three
/// context lines on each side; line numbers are one-based.
#[test]
fn a_changed_middle_line_gives_one_hunk_with_three_context_lines() {
    let old: String = (1..=10).map(|n| format!("l{n}\n")).collect();
    let new = old.replace("l5\n", "L5\n");
    assert_eq!(
        replacement_diff(Some(&old), &new),
        "@@ -2,7 +2,7 @@\n l2\n l3\n l4\n-l5\n+L5\n l6\n l7\n l8"
    );

    // A changed first line has no leading context and starts at line 1.
    let new = old.replace("l1\n", "L1\n");
    assert_eq!(
        replacement_diff(Some(&old), &new),
        "@@ -1,4 +1,4 @@\n-l1\n+L1\n l2\n l3\n l4"
    );

    // Inserted lines: the old range is shorter than the new range.
    let new = old.replace("l5\n", "l5\nx\ny\n");
    assert_eq!(
        replacement_diff(Some(&old), &new),
        "@@ -3,6 +3,8 @@\n l3\n l4\n l5\n+x\n+y\n l6\n l7\n l8"
    );
}

#[tokio::test]
async fn rewriting_the_same_or_empty_content_reports_no_textual_changes() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("file.txt"), "one\n").unwrap();
    let tool = WriteTool::new(workspace(root.path()));

    let same = run(&tool, r#"{"path":"file.txt","content":"one\n"}"#).await;
    assert!(!same.is_error, "{same:?}");
    assert_eq!(
        same.content,
        "wrote file.txt (4 bytes)\n(no textual changes)"
    );

    let empty = run(&tool, r#"{"path":"empty.txt","content":""}"#).await;
    assert!(!empty.is_error, "{empty:?}");
    assert_eq!(
        empty.content,
        "wrote empty.txt (0 bytes)\n(no textual changes)"
    );
    assert_eq!(std::fs::read(root.path().join("empty.txt")).unwrap(), b"");
}

/// A previous file of exactly `MAX_DIFF_INPUT_BYTES` is still small enough to
/// diff, and the diff is computed from all of its bytes.
#[tokio::test]
async fn a_previous_file_at_the_diff_input_limit_is_diffed_in_full() {
    let max = MAX_DIFF_INPUT_BYTES as usize;
    let lines = max / 2;
    let body = "x\n".repeat(lines - 1);
    let old = format!("{body}y\n");
    let new = format!("{body}z\n");
    assert_eq!(old.len(), max);
    assert_eq!(new.len(), max);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("big.txt"), &old).unwrap();
    let tool = WriteTool::new(workspace(root.path()));

    let arguments = serde_json::json!({"path": "big.txt", "content": new}).to_string();
    let result = run(&tool, &arguments).await;
    assert!(!result.is_error, "{result:?}");
    let first = lines - 3;
    assert_eq!(
        result.content,
        format!("wrote big.txt ({max} bytes)\n@@ -{first},4 +{first},4 @@\n x\n x\n x\n-y\n+z")
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("big.txt")).unwrap(),
        new
    );
}

#[tokio::test]
async fn new_content_over_the_diff_input_limit_has_no_diff() {
    let root = tempfile::tempdir().unwrap();
    let tool = WriteTool::new(workspace(root.path()));
    let content = "a".repeat(MAX_DIFF_INPUT_BYTES as usize + 1);

    let arguments = serde_json::json!({"path": "big.txt", "content": content}).to_string();
    let result = run(&tool, &arguments).await;
    assert!(
        !result.is_error,
        "{}",
        &result.content[..result.content.len().min(200)]
    );
    assert_eq!(
        result.content,
        "wrote big.txt (1048577 bytes)\n(diff unavailable: new content is too large)"
    );
    assert_eq!(
        std::fs::read(root.path().join("big.txt")).unwrap().len(),
        MAX_DIFF_INPUT_BYTES as usize + 1
    );
}

/// A FIFO is not a regular file, so it has no previous text to diff; the
/// write replaces it with a regular file.
#[tokio::test]
async fn a_previous_fifo_is_replaced_without_a_diff() {
    let root = tempfile::tempdir().unwrap();
    let pipe = root.path().join("pipe");
    nix::unistd::mkfifo(&pipe, Mode::from_bits_truncate(0o600)).unwrap();
    let tool = WriteTool::new(workspace(root.path()));

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        run(&tool, r#"{"path":"pipe","content":"new"}"#),
    )
    .await
    .expect("a FIFO must not block the write");
    assert!(!result.is_error, "{result:?}");
    assert_eq!(
        result.content,
        "wrote pipe (3 bytes)\n(diff unavailable: previous content is not a small regular text file)"
    );
    assert!(std::fs::symlink_metadata(&pipe).unwrap().is_file());
    assert_eq!(std::fs::read_to_string(&pipe).unwrap(), "new");
}

/// A previous file that cannot be opened (mode 000) is not treated as a
/// missing file: the write succeeds and says the diff is unavailable.
#[tokio::test]
async fn an_unreadable_previous_file_is_replaced_without_a_diff() {
    if nix::unistd::geteuid().is_root() {
        // Root opens a mode-000 file, so the open failure cannot be produced.
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file.txt");
    std::fs::write(&path, "old").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let tool = WriteTool::new(workspace(root.path()));

    let result = run(&tool, r#"{"path":"file.txt","content":"new"}"#).await;
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    assert!(!result.is_error, "{result:?}");
    assert_eq!(
        result.content,
        "wrote file.txt (3 bytes)\n(diff unavailable: previous content could not be read)"
    );
    assert_eq!(mode, 0o000, "mode = {mode:#o}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
}

/// A stat failure other than "not found" stops the write before the rename,
/// so a symbolic-link loop at the destination is left in place.
#[test]
fn a_stat_failure_other_than_not_found_stops_the_write() {
    let root = tempfile::tempdir().unwrap();
    let link = root.path().join("loop");
    std::os::unix::fs::symlink("loop", &link).unwrap();
    let workspace = workspace(root.path());

    let error = write_file_atomic(&workspace, Path::new("loop"), b"new", &PosixPublish)
        .expect_err("a looping destination must not be written");
    let AtomicWriteError::BeforeRename(message) = &error else {
        panic!("expected a failure before the rename: {error:?}");
    };
    let expected = workspace.root_fs().stat(Path::new("loop")).unwrap_err();
    assert_ne!(expected.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(message, &expected.to_string());
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let names: Vec<_> = std::fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["loop"]);
}
