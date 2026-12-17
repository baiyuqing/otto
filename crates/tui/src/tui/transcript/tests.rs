use otto_core::model::{Block, BlockType, Message, Role};
use unicode_width::UnicodeWidthStr;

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

fn column_of(text: &str, needle: &str) -> usize {
    text[..text.find(needle).expect("text contains needle")].width()
}

fn entry(kind: EntryKind, raw: &str) -> Entry {
    Entry {
        id: "e1".to_string(),
        kind: Some(kind),
        raw: raw.to_string(),
        ..Entry::default()
    }
}

fn tool_entry(name: &str, args: &str, output: &str) -> Entry {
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

#[test]
fn only_renderer_authored_tool_hints_are_clickable() {
    let fake = entry(EntryKind::Assistant, "… +4 lines (Ctrl+O)");
    let tool = tool_entry("bash", "{}", "one\ntwo\nthree\nfour\nfive\nsix\nseven");
    let entries = vec![fake, tool];
    let mut cache = render_cache::RenderCache::default();
    cache.sync(&entries, false, 80);
    let hint = (0..cache.row_count())
        .find_map(|row| {
            let line = cache.rows(row..row + 1);
            let text = row_text(&line[0]);
            text.find("(Ctrl+O)")
                .map(|_| (row, column_of(&text, "(Ctrl+O)")))
        })
        .unwrap();
    assert!(!tool_hint_at(&cache, &entries, false, hint.0, hint.1));
    let real = (0..cache.row_count())
        .find_map(|row| {
            let line = cache.rows(row..row + 1);
            let text = row_text(&line[0]);
            text.rfind("(Ctrl+O)")
                .filter(|_| row > hint.0)
                .map(|byte| (row, text[..byte].width()))
        })
        .unwrap();
    assert!(tool_hint_at(&cache, &entries, false, real.0, real.1));
    assert!(!tool_hint_at(&cache, &entries, false, real.0, real.1 - 1));
    assert!(!tool_hint_at(&cache, &entries, false, real.0, real.1 + 8));
    cache.sync(&entries, true, 80);
    let collapse = (0..cache.row_count())
        .find_map(|row| {
            let line = cache.rows(row..row + 1);
            let text = row_text(&line[0]);
            text.find("(Ctrl+O to collapse)")
                .map(|_| (row, column_of(&text, "(Ctrl+O to collapse)")))
        })
        .unwrap();
    assert!(tool_hint_at(&cache, &entries, true, collapse.0, collapse.1));
    assert!(!tool_hint_at(
        &cache,
        &entries,
        true,
        collapse.0,
        collapse.1 - 1
    ));
}

#[test]
fn tool_arguments_display_unicode_but_preserve_literal_escapes_and_controls() {
    let args =
        r#"{"路径":"中文/\ud83d\ude80\u0026\u003c\u003e","literal":"\\u0026","control":"\u001b"}"#;
    let entry = tool_entry("bash", args, "");
    for details in [false, true] {
        let text = rows(&entry_lines(&entry, details, 200)).join("\n");
        assert_eq!(text.contains("中文/🚀&<>"), details, "{text}");
        if details {
            assert!(text.contains(r#"\\u0026"#), "{text}");
        }
        assert!(!text.contains('\u{1b}'), "raw terminal escape");
    }
    let text = rows(&entry_lines(&entry, true, 200)).join("\n");
    assert!(text.contains(r#"\u001b"#), "{text}");
}

#[test]
fn a_wrapped_prompt_is_marked_once_and_then_aligned() {
    let rendered = entry_lines(&entry(EntryKind::User, "alpha bravo charlie"), false, 12);
    let rows = rows(&rendered);
    assert!(rows.len() > 1, "expected a wrapped prompt");
    assert!(rows[0].starts_with(USER_MARK), "{:?}", rows[0]);
    for row in &rows[1..] {
        assert!(
            row.starts_with("  "),
            "{row:?} is not aligned under the marker"
        );
        assert!(!row.starts_with(USER_MARK), "{row:?} repeats the marker");
    }
}

#[test]
fn a_prompt_is_green_including_its_marker() {
    let rendered = entry_lines(&entry(EntryKind::User, "hi"), false, 40);
    for span in &rendered[0].spans {
        assert_eq!(span.style.fg, Some(Color::Green));
    }
}

#[test]
fn a_multi_line_prompt_keeps_its_own_line_breaks_under_one_marker() {
    let rendered = entry_lines(&entry(EntryKind::User, "one\ntwo"), false, 40);
    let padded = rows(&rendered);
    let rows: Vec<&str> = padded.iter().map(|row| row.trim_end()).collect();
    assert_eq!(rows, ["❯ one", "  two"]);
}

#[test]
fn prompts_have_no_background_on_wrapped_or_empty_padding_rows() {
    let rendered = entry_lines(&entry(EntryKind::User, "alpha bravo charlie"), false, 12);
    assert!(rendered.len() > 1, "expected a wrapped prompt");
    for line in &rendered {
        for span in &line.spans {
            assert_eq!(span.style.bg, None, "{:?} has a background", span.content);
        }
        assert!(line.style.bg.is_none());
    }

    let rendered = entry_lines(&entry(EntryKind::User, "集群数量极多"), false, 9);
    assert_eq!(rows(&rendered).len(), 2);
    for line in &rendered {
        assert_eq!(line.width(), 9);
        assert!(line.spans.iter().all(|span| span.style.bg.is_none()));
    }
}

#[test]
fn an_empty_prompt_line_keeps_its_marker_without_background() {
    let rendered = entry_lines(&entry(EntryKind::User, "one\n\ntwo"), false, 40);
    assert_eq!(
        rows(&rendered)
            .iter()
            .map(|row| row.trim_end())
            .collect::<Vec<_>>(),
        ["❯ one", "", "  two"]
    );
    assert!(
        rendered
            .iter()
            .flat_map(|line| &line.spans)
            .all(|span| span.style.bg.is_none())
    );
}

#[test]
fn reasoning_text_is_dimmed() {
    let rendered = entry_lines(&entry(EntryKind::Reasoning, "weigh **options**"), false, 40);
    assert!(!rendered.is_empty());
    for span in rendered.iter().flat_map(|line| &line.spans) {
        assert!(
            span.style.add_modifier.contains(Modifier::DIM),
            "{:?} is not dim",
            span.content
        );
    }
}

#[test]
fn a_reply_is_not_banded_or_padded() {
    let rendered = entry_lines(
        &entry(EntryKind::Assistant, "it guards the query"),
        false,
        40,
    );
    assert_eq!(
        rows(&rendered),
        ["⏺ it guards the query"],
        "reply text must remain visible"
    );
    for line in &rendered {
        assert!(
            row_text(line).width() < 40,
            "{:?} was padded",
            row_text(line)
        );
        for span in &line.spans {
            assert_eq!(span.style.bg, None, "{:?} is banded", span.content);
        }
    }
}

#[test]
fn a_reply_gets_one_bullet_and_an_aligned_indent() {
    let rendered = entry_lines(
        &entry(EntryKind::Assistant, "alpha bravo charlie"),
        false,
        12,
    );
    let rows = rows(&rendered);
    assert!(rows.len() > 1, "expected a wrapped reply");
    assert!(rows[0].starts_with(BULLET_MARK), "{:?}", rows[0]);
    for row in &rows[1..] {
        assert!(
            row.starts_with("  "),
            "{row:?} is not aligned under the bullet"
        );
        assert!(!row.starts_with(BULLET_MARK), "{row:?} repeats the bullet");
    }
}

#[test]
fn a_reply_keeps_its_bullet_across_its_own_paragraphs() {
    let rendered = entry_lines(&entry(EntryKind::Assistant, "one\n\ntwo"), false, 40);
    let rows = rows(&rendered);
    assert_eq!(rows.first().map(String::as_str), Some("⏺ one"));
    assert_eq!(
        rows.last().map(String::as_str),
        Some("  two"),
        "both reply paragraphs must be visible: {rows:?}"
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row.starts_with(BULLET_MARK))
            .count(),
        1,
        "only the first row of an entry is bulleted: {rows:?}"
    );
}

#[test]
fn a_prompt_and_the_reply_after_it_are_separated_and_distinct() {
    let rendered = lines(
        &[
            entry(EntryKind::User, "what does this do"),
            entry(EntryKind::Assistant, "it guards the query"),
        ],
        false,
        40,
    );
    let rows = rows(&rendered);
    assert_eq!(rows[0].trim_end(), "❯ what does this do");
    assert_eq!(rows[1], "");
    assert_eq!(rows[2], "⏺ it guards the query");
}

#[test]
fn an_empty_entry_renders_nothing() {
    assert!(entry_lines(&entry(EntryKind::Assistant, ""), false, 40).is_empty());
    assert!(lines(&[entry(EntryKind::Assistant, "")], false, 40).is_empty());
}

#[test]
fn a_prompt_wraps_by_display_column_not_character_count() {
    let rendered = entry_lines(&entry(EntryKind::User, "集群数量极多"), false, 8);
    assert_eq!(rows(&rendered), ["❯ 集群数", "  量极多"]);
}

#[test]
fn cancelled_execution_keeps_timing_identity_and_raw_details_at_narrow_width() {
    let mut call = tool_entry(
        "bash",
        r#"{"command":"private command"}"#,
        "cancelled output",
    );
    call.id = "operation:op_cancelled".into();
    call.operation_id = Some("op_cancelled".into());
    call.disposition = Some(OperationDisposition::Cancelled);
    call.effect_certainty = Some(EffectCertainty::Unknown);
    call.tool_error = true;
    call.tool_elapsed = Some(std::time::Duration::from_millis(1250));
    let compact = rows(&entry_lines(&call, false, 26)).join("\n");
    let flat_compact: String = compact.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("cancelled"));
    assert!(compact.contains("1.2s"));
    assert!(flat_compact.contains("privatecommand"));
    assert!(!flat_compact.contains("op_cancelled"));
    let expanded = rows(&entry_lines(&call, true, 26)).join("\n");
    // Wrapping may insert gutter indentation; compare the full rendered text
    // without whitespace to prove IDs and raw data are not truncated.
    let flat: String = expanded.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(flat.contains("operation:op_cancelled"));
    assert!(flat.contains(&call.tool_call_id));
    assert!(flat.contains("privatecommand"));
    assert!(expanded.contains("execution 1.2s"));
}

#[test]
fn a_folded_tool_call_shows_its_name_and_a_result_under_it() {
    let rendered = entry_lines(
        &tool_entry("bash", "{\"command\":\"ls\"}", "one"),
        false,
        60,
    );
    let rows = rows(&rendered);
    assert_eq!(rows, ["⏺ bash(ls)", "  ⎿ completed", "    one"]);
}

#[test]
fn expanded_file_edits_show_colored_hunks() {
    let output = "edited src/main.rs\n@@ -1,2 +1,2 @@\n old\n-before\n+after\n note";
    let rendered = entry_lines(&tool_entry("edit", "", output), true, 80);
    let text = rows(&rendered);
    assert!(text.iter().any(|line| line.contains("-before")), "{text:?}");
    assert!(text.iter().any(|line| line.contains("+after")), "{text:?}");
    let line_style = |needle: &str| {
        rendered
            .iter()
            .find(|line| row_text(line).contains(needle))
            .unwrap()
            .spans
            .last()
            .unwrap()
            .style
            .fg
    };
    assert_eq!(line_style("@@ -1"), Some(Color::Cyan));
    assert_eq!(line_style("-before"), Some(Color::Red));
    assert_eq!(line_style("+after"), Some(Color::Green));

    let write = entry_lines(
        &tool_entry("write", "", "wrote x (2 bytes)\n@@ -0,0 +1,1 @@\n+x"),
        true,
        80,
    );
    assert!(
        write
            .iter()
            .flat_map(|line| &line.spans)
            .any(|span| { span.content.as_ref() == "+x" && span.style.fg == Some(Color::Green) }),
        "write addition must be green: {write:?}"
    );
}

#[test]
fn a_resumed_write_keeps_its_recorded_diff() {
    let history = [
        Message {
            role: Role::Assistant,
            blocks: vec![Block {
                block_type: BlockType::ToolCall,
                tool_call_id: "call-1".into(),
                tool_name: "write".into(),
                ..Block::default()
            }],
            ..Message::default()
        },
        Message {
            role: Role::Tool,
            blocks: vec![Block {
                block_type: BlockType::ToolResult,
                tool_call_id: "call-1".into(),
                tool_name: "write".into(),
                text: "wrote x (2 bytes)\n@@ -0,0 +1,1 @@\n+x".into(),
                ..Block::default()
            }],
            ..Message::default()
        },
    ];
    let (entries, _) = super::super::entries::entries_from_history(&history);
    let rendered = lines(&entries, true, 80);
    let rows = rows(&rendered);
    assert!(
        rows.windows(3).any(|diff| {
            diff[0].ends_with("wrote x (2 bytes)")
                && diff[1].trim() == "@@ -0,0 +1,1 @@"
                && diff[2].trim() == "+x"
        }),
        "recorded diff rows must remain visible in order: {rows:?}"
    );
}

#[test]
fn failed_edits_show_their_error_lines_and_diff_text_escapes_controls() {
    let mut failed = tool_entry("edit", "", "edit failed\nline 2\nline 3\nline 4");
    failed.tool_error = true;
    let text = rows(&entry_lines(&failed, false, 80)).join("\n");
    assert!(text.contains("  ⎿ error\n"), "{text}");
    assert!(
        text.contains("edit failed") && text.contains("line 4"),
        "{text}"
    );
    let output = "edited x\n@@ -1,1 +1,1 @@\n-old\n+new\u{1b}[31m";
    let joined = rows(&entry_lines(&tool_entry("edit", "", output), true, 80)).join("\n");
    assert!(joined.contains(r"\x1b"), "{joined}");
    assert!(!joined.contains('\u{1b}'), "{joined}");
}

#[test]
fn a_folded_tool_call_bullet_is_cyan_and_its_name_bold() {
    let rendered = entry_lines(&tool_entry("read", "", "ok"), false, 60);
    assert_eq!(rendered[0].spans[0].style.fg, Some(Color::Cyan));
    assert!(
        rendered[0].spans[1]
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
}

#[test]
fn a_folded_tool_call_shows_at_most_four_result_lines() {
    let rendered = entry_lines(&tool_entry("grep", "", "l1\nl2\nl3\nl4\nl5\nl6"), false, 60);
    assert_eq!(
        rows(&rendered),
        [
            "⏺ grep",
            "  ⎿ l1",
            "    l2",
            "    l3",
            "    l4",
            "    … +2 lines (Ctrl+O)"
        ]
    );
}

#[test]
fn a_folded_tool_call_cuts_a_long_result_line() {
    let long = format!("sample result: {}", "x".repeat(300));
    let mut call = tool_entry("bash", "", &long);
    call.tool_error = true;
    let rendered = entry_lines(&call, false, 200);
    let rows = rows(&rendered);
    assert!(
        rows[2].contains("sample result: "),
        "preview must retain the beginning: {:?}",
        rows[2]
    );
    assert_eq!(rows[2].width(), 200, "{:?}", rows[2]);
    assert!(rows[2].ends_with('…'), "{:?}", rows[2]);
}

#[test]
fn a_tool_call_with_no_output_says_so() {
    let rendered = entry_lines(&tool_entry("write", "", "  \n "), false, 60);
    assert_eq!(rows(&rendered), ["⏺ write", "  ⎿ (No output)"]);
}

#[test]
fn a_running_tool_call_has_explicit_status() {
    let mut call = tool_entry("bash", "", "");
    call.tool_done = false;
    let rendered = entry_lines(&call, false, 60);
    assert_eq!(rows(&rendered), ["⏺ bash", "  ⎿ running"]);
}

#[test]
fn a_failed_tool_call_shows_its_result_in_red() {
    let mut call = tool_entry("bash", "", "boom");
    call.tool_error = true;
    let rendered = entry_lines(&call, false, 60);
    let result = &rendered[1];
    assert_eq!(row_text(result), "  ⎿ error");
    assert_eq!(result.spans[0].style.fg, Some(Color::Red));
    assert_eq!(row_text(&rendered[2]), "    boom");
    assert!(
        rendered[2]
            .spans
            .iter()
            .any(|span| { span.content.contains("boom") && span.style.fg == Some(Color::Red) }),
        "the failure text must be red: {:?}",
        rendered[2]
    );
}

#[test]
fn unknown_outcome_is_a_warning_even_when_the_tool_errored() {
    let mut call = tool_entry("bash", "", "connection lost");
    call.tool_error = true;
    call.disposition = Some(OperationDisposition::Interrupted);
    call.effect_certainty = Some(EffectCertainty::Unknown);
    let rendered = entry_lines(&call, false, 100);
    assert_eq!(
        rows(&rendered)[1..],
        [
            "  ⎿ effect unknown · Outcome unknown — check effects before retrying",
            "    connection lost"
        ]
    );
    assert_eq!(rendered[1].spans[0].style.fg, Some(Color::Yellow));
    assert!(
        rendered[1].spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert!(
        rendered[2].spans.iter().any(|span| {
            span.content.contains("connection lost")
                && span.style.fg == Some(Color::Yellow)
                && span.style.add_modifier.contains(Modifier::BOLD)
        }),
        "warning text itself must be yellow and bold: {:?}",
        rendered[2]
    );
}

#[test]
fn completed_error_has_a_known_result_label() {
    let mut call = tool_entry("bash", "", "exit 1");
    call.tool_error = true;
    call.disposition = Some(OperationDisposition::Error);
    call.effect_certainty = Some(EffectCertainty::Completed);
    assert_eq!(
        rows(&entry_lines(&call, false, 100))[1..],
        ["  ⎿ error · Failed with a known result", "    exit 1"]
    );
}

#[test]
fn legacy_error_preserves_actionable_text_without_fabricating_metadata() {
    let mut call = tool_entry(
        "bash",
        "",
        "Outcome unknown — check effects before retrying",
    );
    call.tool_error = true;
    let rendered = entry_lines(&call, false, 100);
    assert_eq!(
        row_text(&rendered[2]),
        "    Outcome unknown — check effects before retrying",
        "legacy error must show the original message exactly once"
    );
    assert_eq!(row_text(&rendered[1]), "  ⎿ error");
    assert_eq!(rendered[1].spans[0].style.fg, Some(Color::Red));
}

#[test]
fn compact_tool_rows_show_named_results_and_keep_expanded_output() {
    let cases = [
        (
            "update_plan",
            "{}",
            "Plan updated: 2 of 3 completed; in progress: verify",
            "Plan updated: 2 of 3",
        ),
        (
            "skill",
            r#"{"name":"rust-best-practices"}"#,
            "skill: rust-best-practices\nlocation: elsewhere\nsecret body",
            "rust-best-practices · completed",
        ),
        (
            "list_models",
            "{}",
            "provider/model-one\nprovider/model-two\n[catalog truncated/filtered: 1 entry not shown]",
            "2 models shown",
        ),
        (
            "bash",
            r#"{"command":"printf hello"}"#,
            "stdout_bytes: 5\nstdout_log: workspace/log\nstderr_bytes: 0\nexit_code: 0\nstdout:\nhello",
            "⏺ bash(printf hello) · 5.0s\n  ⎿ exit_code: 0\n    hello",
        ),
    ];
    for (name, args, output, expected) in cases {
        let mut call = tool_entry(name, args, output);
        call.tool_elapsed = Some(std::time::Duration::from_secs(5));
        let compact = rows(&entry_lines(&call, false, 150)).join("\n");
        assert!(compact.contains(expected), "{name}: {compact}");
        assert!(
            !compact.contains("provider: call-1") && compact.contains("5.0s"),
            "{compact}"
        );
        assert!(
            !compact.contains("workspace/log") && !compact.contains("secret body"),
            "{compact}"
        );
        let expanded = rows(&entry_lines(&call, true, 150)).join("\n");
        assert!(
            expanded.contains("call-1") && expanded.contains("5.0s"),
            "{name}: {expanded}"
        );
        assert!(
            expanded.contains(output.lines().next().unwrap()),
            "{name}: {expanded}"
        );
    }
}

#[test]
fn adjacent_tool_calls_are_separate_blocks_with_a_blank_row_in_both_views() {
    let entries = [
        entry(EntryKind::User, "start"),
        tool_entry("update_plan", "{}", "Plan updated: 1 of 2"),
        tool_entry("list_models", "{}", "provider/model"),
        entry(EntryKind::Assistant, "done"),
    ];
    let compact = rows(&lines(&entries, false, 100));
    let first = compact
        .iter()
        .position(|line| line == "⏺ update_plan")
        .unwrap();
    assert_eq!(compact[first + 1], "  ⎿ Plan updated: 1 of 2");
    assert_eq!(compact[first + 2], "");
    assert_eq!(compact[first + 3], "⏺ list_models");
    assert_eq!(compact[first + 4], "  ⎿ 1 models shown");
    assert_eq!(compact[first + 5], "");
    assert!(
        !compact.iter().any(|line| line.contains("tools completed")),
        "{compact:?}"
    );
    let expanded = rows(&lines(&entries, true, 100));
    let first = expanded
        .iter()
        .position(|line| line.starts_with("⏺ update_plan"))
        .unwrap();
    let second = expanded
        .iter()
        .position(|line| line.starts_with("⏺ list_models"))
        .unwrap();
    assert!(
        expanded[first..second].contains(&String::new()),
        "{expanded:?}"
    );
}

#[test]
fn expanded_details_show_the_call_id_and_every_output_line() {
    let rendered = entry_lines(&tool_entry("bash", "{}", "l1\nl2\nl3\nl4"), true, 60);
    let rows = rows(&rendered);
    assert_eq!(rows[0], "⏺ bash (t1, provider: call-1)");
    assert_eq!(rows[1].trim(), "{}");
    let output: Vec<_> = rows[2..].iter().map(|row| row.trim()).collect();
    assert_eq!(
        output,
        ["⎿ l1", "l2", "l3", "l4", "(Ctrl+O to collapse)"],
        "expanded output must retain every line in order before its renderer hint"
    );
    assert!(
        !rows.iter().any(|row| row.contains("ctrl+o")),
        "expanded output is not counted: {rows:?}"
    );
}

#[test]
fn an_error_entry_is_red() {
    let rendered = entry_lines(&entry(EntryKind::Error, "it broke"), false, 40);
    assert_eq!(rendered[0].spans[0].style.fg, Some(Color::Red));
    assert!(rows(&rendered)[0].starts_with(BULLET_MARK));
}

#[test]
fn a_compaction_entry_uses_the_system_marker() {
    let rendered = entry_lines(&entry(EntryKind::Compaction, "checkpoint"), false, 40);
    assert_eq!(
        rows(&rendered),
        [format!("{SYSTEM_MARK}checkpoint")],
        "compaction text must follow its system marker"
    );
}

#[test]
fn a_narrow_width_does_not_panic() {
    for width in [0usize, 1, 2, 3, 4] {
        let _ = lines(
            &[
                entry(EntryKind::User, "alpha"),
                entry(EntryKind::Assistant, "bravo"),
                tool_entry("bash", "{\"command\":\"ls\"}", "one\ntwo"),
            ],
            false,
            width,
        );
    }
}
#[test]
fn compact_hides_raw_arguments_and_shows_the_output_of_other_tools() {
    let entry = tool_entry(
        "custom_tool",
        r#"{"secret":"hidden-argument"}"#,
        "hidden-output\n@@ diff",
    );
    let compact = rows(&entry_lines(&entry, false, 80)).join("\n");
    assert_eq!(compact, "⏺ custom_tool\n  ⎿ hidden-output\n    @@ diff");
    for raw in ["hidden-argument", "secret", "call-1"] {
        assert!(!compact.contains(raw), "{compact}");
    }
    let detail = rows(&entry_lines(&entry, true, 80)).join("\n");
    assert!(detail.contains("hidden-argument") && detail.contains("hidden-output"));
}

#[test]
fn compact_known_target_and_running_status() {
    let mut entry = tool_entry(
        "read",
        r#"{"path":"src/main.rs","other":"hidden"}"#,
        "partial output",
    );
    entry.tool_done = false;
    let compact = rows(&entry_lines(&entry, false, 80));
    assert_eq!(compact.len(), 2, "{compact:?}");
    assert!(
        compact == ["⏺ read(src/main.rs)", "  ⎿ running"],
        "running summary must not include a completed result: {compact:?}"
    );
    assert!(!compact.iter().any(|row| row.contains("hidden")));
}
#[test]
fn compact_omits_identity_and_details_retain_full_identity() {
    let mut call = tool_entry("read", "", "done");
    call.id = "operation:op_a_long_native_identity_123456789".into();
    let compact = rows(&entry_lines(&call, false, 100)).join("\n");
    assert!(!compact.contains(&call.id));
    assert!(!compact.contains(&call.tool_call_id));
    let details = rows(&entry_lines(&call, true, 160));
    assert_eq!(
        details[0],
        format!("⏺ read ({}, provider: {})", call.id, call.tool_call_id),
        "detail header must label the provider call ID"
    );
}
