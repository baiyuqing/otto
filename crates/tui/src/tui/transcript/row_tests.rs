//! Tool call rows: the outcome label and diff colours of the `Ctrl+O` view,
//! the collapse hint's clickable columns, and the default view's numbered
//! diff and summary rows.

use super::*;

fn row_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn rows(lines: &[Line<'_>]) -> Vec<String> {
    lines.iter().map(row_text).collect()
}

fn tool(name: &str, args: &str, output: &str) -> Entry {
    Entry {
        id: "t1".to_string(),
        kind: Some(EntryKind::Tool),
        tool_call_id: "call-1".to_string(),
        tool_name: name.to_string(),
        tool_args: args.to_string(),
        tool_output: output.to_string(),
        tool_done: true,
        ..Entry::default()
    }
}

/// The style of the span whose text is exactly `text`.
fn style_of(lines: &[Line<'_>], text: &str) -> Style {
    lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .find(|span| span.content == text)
        .unwrap_or_else(|| panic!("{text:?} in {:?}", rows(lines)))
        .style
}

const HEADER: &str = "⏺ bash (t1, provider: call-1)";
const COLLAPSE: &str = "    (Ctrl+O to collapse)";

#[test]
fn a_completed_call_shows_completed_under_the_header_in_the_details_view() {
    let mut entry = tool("bash", "", "done");
    entry.effect_certainty = Some(EffectCertainty::Completed);
    entry.disposition = Some(OperationDisposition::Succeeded);
    assert_eq!(
        rows(&entry_lines(&entry, true, 80)),
        [HEADER, "  ⎿ Completed", "    done", COLLAPSE]
    );

    entry.disposition = Some(OperationDisposition::Error);
    assert_eq!(
        rows(&entry_lines(&entry, true, 80)),
        [
            HEADER,
            "  ⎿ Failed with a known result",
            "    done",
            COLLAPSE
        ]
    );

    // Without a known outcome the first output row carries the result mark.
    entry.effect_certainty = None;
    entry.disposition = None;
    assert_eq!(
        rows(&entry_lines(&entry, true, 80)),
        [HEADER, "  ⎿ done", COLLAPSE]
    );
}

/// Only a successful `edit` or `write` whose output starts with
/// `edited`/`wrote` and holds a hunk is coloured as a diff.
#[test]
fn only_a_successful_file_edit_with_a_hunk_is_coloured_as_a_diff() {
    let diff = "edited a.txt\n@@ -1 +1 @@\n-removed\n+added";
    let dim = Style::default().add_modifier(Modifier::DIM);
    let green = Style::default().fg(Color::Green);
    let red = Style::default().fg(Color::Red);
    let cyan = Style::default().fg(Color::Cyan);

    let edit = entry_lines(&tool("edit", "", diff), true, 80);
    assert_eq!(style_of(&edit, "+added"), green);
    assert_eq!(style_of(&edit, "-removed"), red);
    assert_eq!(style_of(&edit, "@@ -1 +1 @@"), cyan);
    assert_eq!(style_of(&edit, "edited a.txt"), dim);

    // Not a file tool: the same text keeps the result style.
    let bash = entry_lines(&tool("bash", "", diff), true, 80);
    assert_eq!(style_of(&bash, "+added"), dim);
    assert_eq!(style_of(&bash, "@@ -1 +1 @@"), dim);

    // A failed edit is red throughout.
    let mut failed = tool("edit", "", diff);
    failed.tool_error = true;
    let failed = entry_lines(&failed, true, 80);
    assert_eq!(style_of(&failed, "+added"), red);
    assert_eq!(style_of(&failed, "@@ -1 +1 @@"), red);

    // No `edited`/`wrote` line, or no hunk: not a diff.
    let unheaded = entry_lines(&tool("edit", "", "note\n@@ -1 +1 @@\n+added"), true, 80);
    assert_eq!(style_of(&unheaded, "+added"), dim);
    let no_hunk = entry_lines(&tool("write", "", "wrote a.txt\n+added"), true, 80);
    assert_eq!(style_of(&no_hunk, "+added"), dim);
}

/// The collapse hint is clickable over its own 20 columns after the 4-column
/// result gutter, and nowhere else on its row.
#[test]
fn the_collapse_hint_is_clickable_only_over_its_own_columns() {
    let entries = vec![tool("bash", "", "one")];
    let mut cache = render_cache::RenderCache::default();
    cache.sync(&entries, true, 80);
    let row = cache.row_count() - 1;
    assert_eq!(row_text(&cache.rows(row..row + 1)[0]), COLLAPSE);

    let clickable: Vec<usize> = (0..80)
        .filter(|&col| tool_hint_at(&cache, &entries, true, row, col))
        .collect();
    assert_eq!(clickable, (4..24).collect::<Vec<_>>());
}

#[test]
fn removed_rows_are_numbered_by_consecutive_old_file_lines() {
    let entry = tool(
        "edit",
        r#"{"path":"a.txt"}"#,
        "edited a.txt\n@@ -3,3 +3,2 @@\n-old one\n-old two\n same\n+new",
    );
    assert_eq!(
        rows(&entry_lines(&entry, false, 80)),
        [
            "⏺ edit(a.txt)",
            "  ⎿ Added 1 line, removed 2 lines",
            "    3 - old one",
            "    4 - old two",
            "    3   same",
            "    4 + new",
        ]
    );
}

/// The `\ No newline at end of file` marker is a note inside the hunk; the
/// diff rows after it still count.
#[test]
fn a_no_newline_marker_does_not_end_the_hunk() {
    let entry = tool(
        "edit",
        r#"{"path":"a.txt"}"#,
        "edited a.txt\n@@ -1 +1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file",
    );
    assert_eq!(
        rows(&entry_lines(&entry, false, 80)),
        [
            "⏺ edit(a.txt)",
            "  ⎿ Added 1 line, removed 1 line",
            "    1 - old",
            "    \\ No newline at end of file",
            "    1 + new",
            "    \\ No newline at end of file",
        ]
    );
}

/// The first output line is dropped only when it is the `edited`/`wrote`
/// line; otherwise it is part of the diff.
#[test]
fn an_edit_result_without_the_path_line_keeps_its_first_line() {
    let entry = tool("edit", r#"{"path":"a.txt"}"#, "@@ -1 +1 @@\n-old\n+new");
    assert_eq!(
        rows(&entry_lines(&entry, false, 80)),
        [
            "⏺ edit(a.txt)",
            "  ⎿ Added 1 line, removed 1 line",
            "    1 - old",
            "    1 + new",
        ]
    );
}

/// `list_models` counts the models it listed; with no output it shows
/// `(No output)` like every other tool.
#[test]
fn list_models_counts_models_only_when_it_has_output() {
    let listed = tool("list_models", "{}", "model-a\n\n[default]\nmodel-b\n");
    assert_eq!(
        rows(&entry_lines(&listed, false, 80)),
        ["⏺ list_models", "  ⎿ 2 models shown"]
    );
    for output in ["", "  \n"] {
        let empty = tool("list_models", "{}", output);
        assert_eq!(
            rows(&entry_lines(&empty, false, 80)),
            ["⏺ list_models", "  ⎿ (No output)"],
            "{output:?}"
        );
    }
}
