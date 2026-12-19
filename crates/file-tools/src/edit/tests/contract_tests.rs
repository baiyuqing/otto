//! Exact-output tests for argument validation, overlap detection, diff hunks,
//! CR line endings, match-error listings and the affix and truncation helpers.

use super::*;

async fn edit_sample(contents: &str, arguments: serde_json::Value) -> (ToolResult, String) {
    let (root, path) = sample(contents);
    let workspace = workspace(root.path());
    let result = run(
        &EditTool::new(Arc::clone(&workspace)),
        &arguments.to_string(),
    )
    .await;
    (result, std::fs::read_to_string(path).unwrap())
}

fn numbered(prefix: &str, count: usize, width: usize) -> String {
    (1..=count)
        .map(|index| format!("{prefix}{index:0width$}"))
        .collect::<Vec<_>>()
        .join("\n")
}

const AMBIGUOUS_HEAD: &str = "edit failed: old_text matched 2 locations in sample.txt; \
     include more surrounding context to make it unique. Lines around each match:\n";

#[test]
fn the_tool_definition_is_the_edit_schema() {
    let root = tempfile::tempdir().unwrap();
    let tool = EditTool::new(workspace(root.path()));
    let definition = edit_definition();
    assert_eq!(tool.definition(), definition);
    assert_eq!(definition.name, "edit");
    assert!(
        definition
            .description
            .starts_with("Replace unique text fragments in a workspace file."),
        "{definition:?}"
    );
    let parameters: serde_json::Value =
        serde_json::from_str(definition.parameters.as_ref().unwrap().get()).unwrap();
    assert_eq!(parameters["required"], serde_json::json!(["path"]));
    assert_eq!(parameters["additionalProperties"], serde_json::json!(false));
    let mut keys: Vec<_> = parameters["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(keys, ["edits", "new_text", "old_text", "path"]);
    assert_eq!(
        parameters["properties"]["edits"]["items"]["required"],
        serde_json::json!(["old_text", "new_text"])
    );
}

#[tokio::test]
async fn an_empty_old_text_is_a_missing_argument() {
    for arguments in [
        serde_json::json!({"path": "sample.txt", "old_text": "", "new_text": "x"}),
        serde_json::json!({"path": "sample.txt", "edits": [{"old_text": "", "new_text": "x"}]}),
    ] {
        let (result, contents) = edit_sample("a\n", arguments.clone()).await;
        assert!(result.is_error, "{arguments}: {result:?}");
        assert_eq!(result.content, "missing required argument: old_text");
        assert_eq!(contents, "a\n");
    }
}

#[tokio::test]
async fn a_note_starts_on_its_own_line_after_the_diff() {
    let (result, contents) = edit_sample(
        "a\nb\nc\nd\ne\nf\ng\n",
        serde_json::json!({"path": "sample.txt", "old_text": "a\nb\n", "new_text": "x\ny"}),
    )
    .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(contents, "x\nyc\nd\ne\nf\ng\n");
    assert_eq!(
        result.content,
        "edited sample.txt\n@@ -1,6 +1,5 @@\n-a\n-b\n-c\n+x\n+yc\n d\n e\n f\n\
         note: old_text ends with a line break but new_text does not, so the next line now \
         continues the replaced text; if unintended, edit again to restore the line break\n"
    );
}

#[tokio::test]
async fn adjacent_edits_that_do_not_overlap_both_apply() {
    let (result, contents) = edit_sample(
        "abcd\nz",
        serde_json::json!({"path": "sample.txt", "edits": [
            {"old_text": "ab", "new_text": "X"},
            {"old_text": "cd", "new_text": "Y"},
        ]}),
    )
    .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(contents, "XY\nz");
    assert_eq!(
        result.content,
        "edited sample.txt\n@@ -1,2 +1,2 @@\n-abcd\n+XY\n z"
    );
}

#[tokio::test]
async fn an_edit_that_keeps_the_text_reports_no_textual_changes() {
    let (result, contents) = edit_sample(
        "a\nb\nc",
        serde_json::json!({"path": "sample.txt", "old_text": "b", "new_text": "b"}),
    )
    .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(contents, "a\nb\nc");
    assert_eq!(result.content, "edited sample.txt\n(no textual changes)");
}

#[tokio::test]
async fn a_deleted_line_is_a_removal_hunk() {
    let (result, contents) = edit_sample(
        "a\nb\nc",
        serde_json::json!({"path": "sample.txt", "old_text": "b\n", "new_text": ""}),
    )
    .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(contents, "a\nc");
    assert_eq!(
        result.content,
        "edited sample.txt\n@@ -1,3 +1,2 @@\n a\n-b\n c"
    );
}

#[tokio::test]
async fn hunks_whose_context_meets_share_one_header() {
    let (result, contents) = edit_sample(
        &numbered("l", 12, 2),
        serde_json::json!({"path": "sample.txt", "edits": [
            {"old_text": "l02", "new_text": "L02"},
            {"old_text": "l06", "new_text": "L06"},
        ]}),
    )
    .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(
        contents,
        numbered("l", 12, 2)
            .replace("l02", "L02")
            .replace("l06", "L06")
    );
    assert_eq!(
        result.content,
        "edited sample.txt\n@@ -1,9 +1,9 @@\n l01\n-l02\n+L02\n l03\n l04\n l05\n-l06\n+L06\n l07\n l08\n l09"
    );
}

#[tokio::test]
async fn a_later_hunk_header_counts_lines_added_before_it() {
    let (result, _) = edit_sample(
        &numbered("l", 20, 2),
        serde_json::json!({"path": "sample.txt", "edits": [
            {"old_text": "l02", "new_text": "l02\nx\ny"},
            {"old_text": "l15", "new_text": "L15"},
        ]}),
    )
    .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(
        result.content,
        "edited sample.txt\n\
         @@ -1,5 +1,7 @@\n l01\n l02\n+x\n+y\n l03\n l04\n l05\n\
         @@ -12,7 +14,7 @@\n l12\n l13\n l14\n-l15\n+L15\n l16\n l17\n l18"
    );
}

#[tokio::test]
async fn a_file_with_cr_line_endings_keeps_them() {
    let (result, contents) = edit_sample(
        "one\rtwo\rthree\rfour\rfive\rsix\r",
        serde_json::json!({"path": "sample.txt", "old_text": "one", "new_text": "1"}),
    )
    .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(contents, "1\rtwo\rthree\rfour\rfive\rsix\r");
    assert_eq!(
        result.content,
        "edited sample.txt\n@@ -1,4 +1,4 @@\n-one\n+1\n two\n three\n four"
    );
}

#[tokio::test]
async fn an_ambiguous_two_line_match_shows_both_lines_without_elision() {
    let file = "x\na\nb\ny\na\nb\nz\n";
    let (result, contents) = edit_sample(
        file,
        serde_json::json!({"path": "sample.txt", "old_text": "a\nb", "new_text": "X"}),
    )
    .await;
    assert!(result.is_error, "{result:?}");
    assert_eq!(contents, file);
    assert_eq!(
        result.content,
        format!(
            "{AMBIGUOUS_HEAD}match 1, lines 2-3:\n1 | x\n2 | a\n3 | b\n4 | y\n\
             match 2, lines 5-6:\n4 | y\n5 | a\n6 | b\n7 | z"
        )
    );
}

#[tokio::test]
async fn an_ambiguous_match_ending_in_a_line_break_names_one_line() {
    let file = "x\na\ny\na\nz\n";
    let (result, contents) = edit_sample(
        file,
        serde_json::json!({"path": "sample.txt", "old_text": "a\n", "new_text": "X\n"}),
    )
    .await;
    assert!(result.is_error, "{result:?}");
    assert_eq!(contents, file);
    assert_eq!(
        result.content,
        format!(
            "{AMBIGUOUS_HEAD}match 1, line 2:\n1 | x\n2 | a\n3 | y\n\
             match 2, line 4:\n3 | y\n4 | a\n5 | z"
        )
    );
}

#[tokio::test]
async fn a_line_of_exactly_the_shown_limit_is_not_cut() {
    let long = "y".repeat(MAX_SHOWN_LINE_BYTES);
    let (result, _) = edit_sample(
        &format!("k\n{long}\nk\n"),
        serde_json::json!({"path": "sample.txt", "old_text": "k", "new_text": "K"}),
    )
    .await;
    assert!(result.is_error, "{result:?}");
    assert_eq!(
        result.content,
        format!(
            "{AMBIGUOUS_HEAD}match 1, line 1:\n1 | k\n2 | {long}\nmatch 2, line 3:\n2 | {long}\n3 | k"
        )
    );
}

#[tokio::test]
async fn closest_lines_are_numbered_to_the_width_of_the_last_shown_line() {
    // The closest region ends at line 9, so every number is one digit wide.
    let file = format!("{}\n", numbered("l", 12, 1));
    let (result, contents) = edit_sample(
        &file,
        serde_json::json!({"path": "sample.txt", "old_text": "l7\nl8\nl9!", "new_text": "X"}),
    )
    .await;
    assert!(result.is_error, "{result:?}");
    assert_eq!(contents, file);
    assert_eq!(
        result.content,
        "edit failed: old_text was not found in sample.txt. Closest lines in the current file \
         (2 of 3 old_text lines match, ignoring leading and trailing whitespace):\n7 | l7\n8 | l8\n9 | l9"
    );
}

#[test]
fn an_oversized_listing_is_cut_at_its_last_line_break_within_the_limit() {
    // 500 lines of 9 bytes plus a line break: the last break within 4096
    // bytes ends line 409, at offset 4089.
    let lines = vec!["abcdefghi"; 500];
    let text = lines.join("\n");
    let kept = lines[..409].join("\n");
    assert_eq!(truncate_on_line(&text), Some(kept.as_str()));
    assert_eq!(truncate_on_line(&text[..MAX_DIFF_BYTES]), None);
}

#[test]
fn common_affixes_stop_at_rune_boundaries() {
    // "é" is C3 A9, "è" is C3 A8 and "ũ" is C5 A9: a shared first or last
    // byte of a two-byte rune is not a shared rune.
    assert_eq!(common_affixes("a\u{e9}", "a\u{e8}"), (1, 0));
    assert_eq!(common_affixes("\u{e9}", "\u{169}"), (0, 0));
    assert_eq!(common_affixes("x\u{e9}y", "z\u{e9}y"), (0, 3));
}
