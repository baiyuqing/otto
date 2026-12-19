//! Tests that pin the `read` schema, the exact truncation notice and the
//! size limit of `read_validated_text_file`.

use super::*;
use otto_tool::testutil::{MAX_OUTPUT_BYTES, run, workspace};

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
fn the_read_schema_matches_the_recorded_wire_format() {
    let expected = recorded("read");
    assert_eq!(serde_json::to_value(read_definition()).unwrap(), expected);

    let root = tempfile::tempdir().unwrap();
    let tool = ReadTool::new(workspace(root.path()), MAX_OUTPUT_BYTES);
    assert_eq!(serde_json::to_value(tool.definition()).unwrap(), expected);
}

/// The notice counts every byte of the selection that is not shown, and the
/// continuation cursor is the number of characters shown plus the requested
/// `character_offset`.
#[tokio::test]
async fn the_truncation_notice_reports_the_exact_omitted_byte_count() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("sample.txt"), "abcdefghi").unwrap();
    std::fs::write(root.path().join("lines.txt"), "zero\nalpha beta\ngamma\n").unwrap();
    std::fs::write(root.path().join("accent.txt"), "é").unwrap();
    let workspace = workspace(root.path());

    let capped = ReadTool::new(Arc::clone(&workspace), 5);
    let first = run(&capped, r#"{"path":"sample.txt"}"#).await;
    assert!(!first.is_error, "{first:?}");
    assert_eq!(
        first.content,
        "abcde\n[truncated: 4 bytes omitted; continue with offset 1, limit 0, character_offset 5]"
    );

    // Lines 2..=2 are "alpha beta\n" (11 bytes); skipping 2 characters leaves
    // 9 bytes, of which 5 are shown and 4 omitted.
    let ranged = run(
        &capped,
        r#"{"path":"lines.txt","offset":2,"limit":1,"character_offset":2}"#,
    )
    .await;
    assert!(!ranged.is_error, "{ranged:?}");
    assert_eq!(
        ranged.content,
        "pha b\n[truncated: 4 bytes omitted; continue with offset 2, limit 1, character_offset 7]"
    );

    // "é" is two bytes; a one-byte cap shows nothing and omits both.
    let tiny = ReadTool::new(Arc::clone(&workspace), 1);
    let accented = run(&tiny, r#"{"path":"accent.txt"}"#).await;
    assert!(!accented.is_error, "{accented:?}");
    assert_eq!(
        accented.content,
        "[truncated: 2 bytes omitted; configured output cap is too small for the next UTF-8 character]"
    );
}

#[test]
fn a_file_exactly_at_the_limit_is_returned_whole() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("limit.txt");
    let mut content = "a".repeat(MAX_READ_FILE_BYTES as usize - 1);
    content.push('z');
    std::fs::write(&path, &content).unwrap();

    let text = read_validated_text_file(std::fs::File::open(&path).unwrap(), "limit.txt").unwrap();
    assert_eq!(text.len(), MAX_READ_FILE_BYTES as usize);
    assert!(text == content, "the last byte of the file is missing");
}
