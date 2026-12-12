//! The default view of a tool call: header, rows per tool, caps, escaping.

use ratatui::style::Color;
use unicode_width::UnicodeWidthStr;

use super::diff_rows;
use super::*;

fn row_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn compact(entry: &Entry, width: usize) -> Vec<String> {
    entry_lines(entry, false, width)
        .iter()
        .map(row_text)
        .collect()
}

fn call(name: &str, args: &str, output: &str) -> Entry {
    Entry {
        id: "t1".into(),
        kind: Some(EntryKind::Tool),
        tool_call_id: "call-1".into(),
        tool_name: name.into(),
        tool_args: args.into(),
        tool_output: output.into(),
        tool_done: true,
        ..Entry::default()
    }
}

#[test]
fn run_process_keeps_its_command_preview_when_it_finishes() {
    let mut entry = call(
        "run_process",
        r#"{"program":"cargo","args":["test","-p","otto-app"]}"#,
        "stdout_bytes: 0\nstderr_bytes: 0\nstdout_log: logs/test.log\nexit_code: 0",
    );
    let header = "⏺ run_process(cargo test -p otto-app)";
    entry.tool_done = false;
    assert_eq!(compact(&entry, 80), [header, "  ⎿ running"]);
    entry.tool_done = true;
    assert_eq!(
        compact(&entry, 80),
        [header, "  ⎿ exit_code: 0", "    (No output)"]
    );
    entry.tool_error = true;
    entry.tool_output = "exit_code: 1".into();
    assert_eq!(compact(&entry, 80)[1], "  ⎿ error · exit_code: 1");
}

#[test]
fn run_process_details_preserve_the_literal_argument_boundaries() {
    let args = serde_json::json!({
        "program": "printf",
        "args": ["a b", "|", "", "line\n\u{1b}", "x".repeat(100)],
        "justification": "not a command argument",
    });
    let mut entry = call("run_process", &args.to_string(), "");
    entry.tool_done = false;
    let wide = compact(&entry, 200).join("\n");
    assert!(
        wide.contains(r#"printf "a b" "|" "" "line\n\u001b""#),
        "{wide}"
    );
    let narrow = compact(&entry, 40);
    assert_eq!(narrow.len(), 3);
    assert!(narrow[..2].join("").contains('…'));
    let details = entry_lines(&entry, true, 200)
        .iter()
        .map(row_text)
        .collect::<Vec<_>>()
        .join("\n");
    for text in [
        r#"Program: "printf""#,
        r#"Argument 1: "a b""#,
        r#"Argument 2: "|""#,
        r#"Argument 3: """#,
    ] {
        assert!(details.contains(text), "{details}");
    }
    assert!(details.contains(&"x".repeat(100)));
    assert!(!details.contains('\u{1b}'));
    assert!(!details.contains("not a command argument"));
}

const TWO_HUNKS: &str = "edited src/a.rs\n@@ -8,3 +8,4 @@\n ctx\n-old\n+new1\n+new2\n tail\n@@ -98,2 +99,2 @@\n a\n-b\n+c";

#[test]
fn an_edit_with_two_hunks_shows_a_summary_and_numbered_rows() {
    let rendered = compact(&call("edit", r#"{"path":"src/a.rs"}"#, TWO_HUNKS), 80);
    assert_eq!(
        rendered,
        [
            "⏺ edit(src/a.rs)",
            "  ⎿ Added 3 lines, removed 2 lines",
            "      8   ctx",
            "      9 - old",
            "      9 + new1",
            "     10 + new2",
            "     11   tail",
            "    ...",
            "     99   a",
            "     99 - b",
            "    100 + c",
        ]
    );
}

#[test]
fn diff_rows_are_colored_by_kind_and_the_path_line_is_not_repeated() {
    let rendered = entry_lines(
        &call("edit", r#"{"path":"src/a.rs"}"#, TWO_HUNKS),
        false,
        80,
    );
    let style_of = |needle: &str| {
        rendered
            .iter()
            .find(|line| row_text(line).contains(needle))
            .unwrap()
            .spans
            .last()
            .unwrap()
            .style
    };
    assert_eq!(style_of("+ new1").fg, Some(Color::Green));
    assert_eq!(style_of("- old").fg, Some(Color::Red));
    assert_eq!(style_of("  ctx").fg, None);
    assert!(style_of("  ctx").add_modifier.contains(Modifier::DIM));
    let text = rendered.iter().map(row_text).collect::<String>();
    assert!(
        !text.contains("edited src/a.rs") && !text.contains("@@"),
        "{text}"
    );
}

#[test]
fn a_diff_longer_than_twelve_rows_ends_with_the_exact_overflow_count() {
    let mut output = String::from("wrote big.txt (30 bytes)\n@@ -0,0 +1,15 @@");
    for index in 1..=15 {
        output.push_str(&format!("\n+line {index}"));
    }
    let rendered = compact(&call("write", r#"{"path":"big.txt"}"#, &output), 80);
    // header + summary + 12 diff rows + overflow
    assert_eq!(rendered.len(), 1 + 1 + 12 + 1, "{rendered:?}");
    assert_eq!(rendered[1], "  ⎿ Added 15 lines");
    assert_eq!(rendered[2], "     1 + line 1");
    assert_eq!(rendered[13], "    12 + line 12");
    assert_eq!(rendered[14], "    … +3 lines (Ctrl+O)");
}

#[test]
fn trailing_notes_and_the_truncation_line_are_dim_rows_after_the_diff() {
    let output = "edited a.rs\n@@ -1,1 +1,1 @@\n-x\n+y\nnote: the next line now continues\n... (diff truncated)";
    let rendered = entry_lines(&call("edit", r#"{"path":"a.rs"}"#, output), false, 80);
    let text: Vec<String> = rendered.iter().map(row_text).collect();
    assert_eq!(
        text[2..],
        [
            "    1 - x",
            "    1 + y",
            "    note: the next line now continues",
            "    ... (diff truncated)",
        ]
    );
    let note = rendered[4].spans.last().unwrap();
    assert!(note.style.add_modifier.contains(Modifier::DIM));
}

#[test]
fn summaries_use_singular_lines_and_drop_a_zero_part() {
    assert_eq!(diff_rows::summary(1, 0), "Added 1 line");
    assert_eq!(diff_rows::summary(0, 2), "Removed 2 lines");
    assert_eq!(diff_rows::summary(1, 1), "Added 1 line, removed 1 line");
    let rendered = compact(
        &call("edit", r#"{"path":"a"}"#, "edited a\n(no textual changes)"),
        80,
    );
    assert_eq!(rendered, ["⏺ edit(a)", "  ⎿ (no textual changes)"]);
}

#[test]
fn bash_success_shows_stdout_then_stderr_and_no_metadata_or_log_path() {
    let output = "stdout_bytes: 20\nstdout_log: .otto/tool-output/s/abc.log\nstderr_bytes: 4\n\
        stderr_log: .otto/tool-output/s/def.log\nexit_code: 0\nstdout:\nout one\nout two\n\nstderr:\nwarn";
    let rendered = compact(&call("bash", r#"{"command":"make"}"#, output), 80);
    assert_eq!(
        rendered,
        [
            "⏺ bash(make)",
            "  ⎿ exit_code: 0",
            "    out one",
            "    out two",
            "    warn",
        ]
    );
    let sections = "stdout:\nhello\n\nstderr:\n\nexit_code: 0";
    assert_eq!(
        compact(&call("bash", r#"{"command":"echo"}"#, sections), 80)[2],
        "    hello"
    );
    let log_only = "stdout_bytes: 9000\nstdout_log: .otto/tool-output/s/abc.log\nstderr_bytes: 0\nexit_code: 0";
    assert_eq!(
        compact(&call("bash", r#"{"command":"big"}"#, log_only), 80),
        [
            "⏺ bash(big)",
            "  ⎿ exit_code: 0",
            "    stdout 9000 bytes · stderr 0 bytes",
        ]
    );
}

#[test]
fn bash_cards_show_the_exit_status_once_first_on_success_and_on_failure() {
    let ok = "stdout:\nhi\n\nstderr:\n\nexit_code: 0";
    assert_eq!(
        compact(&call("bash", r#"{"command":"echo hi"}"#, ok), 80),
        ["⏺ bash(echo hi)", "  ⎿ exit_code: 0", "    hi"]
    );
    let output = "stdout:\n\nstderr:\nboom\n\nexit_code: 3";
    let mut failed = call("bash", r#"{"command":"false"}"#, output);
    failed.tool_error = true;
    let rendered = compact(&failed, 80);
    assert_eq!(
        rendered,
        ["⏺ bash(false)", "  ⎿ error · exit_code: 3", "    boom"]
    );
    assert_eq!(rendered.join("\n").matches("exit_code").count(), 1);
}

#[test]
fn bash_without_output_says_so() {
    let output = "stdout:\n\nstderr:\n\nexit_code: 0";
    assert_eq!(
        compact(&call("bash", r#"{"command":"true"}"#, output), 80),
        ["⏺ bash(true)", "  ⎿ exit_code: 0", "    (No output)"]
    );
}

#[test]
fn bash_with_six_output_lines_shows_four_and_counts_the_rest() {
    let output = "stdout:\nl1\nl2\nl3\nl4\nl5\nl6\n\nstderr:\n\nexit_code: 0";
    assert_eq!(
        compact(&call("bash", r#"{"command":"seq 6"}"#, output), 80),
        [
            "⏺ bash(seq 6)",
            "  ⎿ exit_code: 0",
            "    l1",
            "    l2",
            "    l3",
            "    l4",
            "    … +2 lines (Ctrl+O)",
        ]
    );
}

#[test]
fn a_failed_bash_call_shows_the_exit_code_and_its_error_lines_in_red() {
    let output = "stdout:\nout\n\nstderr:\nerr one\nerr two\n\nexit_code: 2";
    let mut failed = call("bash", r#"{"command":"make"}"#, output);
    failed.tool_error = true;
    let rendered = entry_lines(&failed, false, 80);
    assert_eq!(
        rendered.iter().map(row_text).collect::<Vec<_>>(),
        [
            "⏺ bash(make)",
            "  ⎿ error · exit_code: 2",
            "    err one",
            "    err two",
            "    out",
        ]
    );
    assert_eq!(rendered[0].spans[0].style.fg, Some(Color::Red));
    for line in &rendered[1..] {
        assert_eq!(line.spans.last().unwrap().style.fg, Some(Color::Red));
    }
}

#[test]
fn a_failure_shows_at_most_four_error_lines_and_counts_the_rest() {
    let mut failed = call("grep", r#"{"pattern":"x"}"#, "e1\ne2\ne3\ne4\ne5");
    failed.tool_error = true;
    let rendered = compact(&failed, 80);
    assert_eq!(rendered.len(), 1 + 1 + 4 + 1, "{rendered:?}");
    assert_eq!(rendered[6], "    … +1 line (Ctrl+O)");
}

#[test]
fn the_header_cuts_a_long_argument_to_two_rows_and_ends_with_an_ellipsis() {
    let command = "git ls-remote --heads origin feat/a feat/b; git worktree remove .worktree/a && git branch -D feat/a && git worktree remove .worktree/b";
    let args = serde_json::json!({ "command": command }).to_string();
    let rendered = compact(&call("bash", &args, "stdout:\nok"), 50);
    assert_eq!(rendered.len(), 4, "{rendered:?}");
    assert!(
        rendered[0].starts_with("⏺ bash(git ls-remote"),
        "{rendered:?}"
    );
    assert!(rendered[1].starts_with("  "), "{rendered:?}");
    assert!(rendered[1].ends_with("…)"), "{rendered:?}");
    assert!(rendered.iter().all(|row| row.width() <= 50), "{rendered:?}");
    // An argument that fits is shown whole, on one row.
    let short = serde_json::json!({ "command": "ls" }).to_string();
    assert_eq!(
        compact(&call("bash", &short, "stdout:\nok"), 50)[0],
        "⏺ bash(ls)"
    );
}

#[test]
fn the_header_shows_only_the_first_line_of_the_argument() {
    let args = serde_json::json!({ "command": "echo one\necho two" }).to_string();
    assert_eq!(compact(&call("bash", &args, ""), 80)[0], "⏺ bash(echo one)");
}

#[test]
fn grep_shows_the_quoted_pattern_and_its_path() {
    let both = r#"{"pattern":"fn main","path":"src"}"#;
    assert_eq!(
        compact(&call("grep", both, "a.rs:1"), 80)[0],
        "⏺ grep(\"fn main\" in src)"
    );
    assert_eq!(
        compact(&call("grep", r#"{"pattern":"x"}"#, "a.rs:1"), 80)[0],
        "⏺ grep(\"x\")"
    );
}

#[test]
fn find_shows_the_quoted_pattern_and_its_path() {
    let both = r#"{"pattern":"**/*.rs","path":"src"}"#;
    assert_eq!(
        compact(&call("find", both, "a.rs"), 80)[0],
        "⏺ find(\"**/*.rs\" in src)"
    );
    assert_eq!(
        compact(&call("find", r#"{"pattern":"*.md"}"#, "a.md"), 80)[0],
        "⏺ find(\"*.md\")"
    );
}

#[test]
fn the_header_names_the_known_argument_of_each_tool() {
    for (name, args, header) in [
        ("read", r#"{"path":"a.rs"}"#, "⏺ read(a.rs)"),
        ("ls", r#"{"path":"src"}"#, "⏺ ls(src)"),
        (
            "web_fetch",
            r#"{"url":"https://example.com"}"#,
            "⏺ web_fetch(https://example.com)",
        ),
        ("web_search", r#"{"query":"rust"}"#, "⏺ web_search(rust)"),
        ("skill", r#"{"name":"review"}"#, "⏺ skill(review)"),
    ] {
        assert_eq!(compact(&call(name, args, "x"), 80)[0], header);
    }
}

#[test]
fn tools_without_a_known_field_show_no_arguments() {
    let entry = call(
        "memory",
        r#"{"action":"search","secret":"hidden-argument","path":"p"}"#,
        "found it",
    );
    assert_eq!(compact(&entry, 80), ["⏺ memory", "  ⎿ found it"]);
    // A known tool whose field is absent shows no parentheses.
    assert_eq!(compact(&call("ls", "{}", "a"), 80)[0], "⏺ ls");
    assert_eq!(compact(&call("bash", "not json", "x"), 80)[0], "⏺ bash");
}

#[test]
fn control_characters_in_arguments_and_output_are_escaped() {
    let args = serde_json::json!({ "command": "echo \u{1b}[31mred" }).to_string();
    let output = "stdout:\n\u{1b}]0;title\u{7}\ttabbed\u{9b}\nplain\r";
    let rendered = compact(&call("bash", &args, output), 80);
    let text = rendered.join("\n");
    assert!(text.contains(r"\x1b"), "{text}");
    assert!(text.contains(r"\x07") && text.contains(r"\x9b"), "{text}");
    assert!(
        !text.chars().any(|ch| ch.is_control() && ch != '\n'),
        "{text:?}"
    );
    let diff = "edited a\n@@ -1,1 +1,1 @@\n-old\u{1b}[2J\n+new\u{1b}[2J";
    let text = compact(&call("edit", r#"{"path":"a\u001b"}"#, diff), 80).join("\n");
    assert!(!text.contains('\u{1b}'), "{text:?}");
}

#[test]
fn a_cjk_line_is_cut_by_display_width_with_an_ellipsis() {
    let output = "集群数量集群数量集群数量集群数量";
    // 4 columns of mark leave 9 columns: four wide characters and `…`.
    let rendered = compact(&call("grep", r#"{"pattern":"x"}"#, output), 13);
    assert_eq!(rendered[1], "  ⎿ 集群数量…");
    assert_eq!(rendered[1].width(), 13);
    // A line that fits exactly is not cut.
    assert_eq!(
        compact(&call("grep", "{}", "集群数量"), 12)[1],
        "  ⎿ 集群数量"
    );
}

#[test]
fn no_row_is_wider_than_the_terminal_whatever_the_width() {
    let entries = [
        call("edit", r#"{"path":"src/a.rs"}"#, TWO_HUNKS),
        call(
            "bash",
            r#"{"command":"printf 集群"}"#,
            "stdout:\n集群数量集群数量\nsecond line is long",
        ),
        call(
            "grep",
            r#"{"pattern":"集群"}"#,
            "a very long output line that has to be cut",
        ),
    ];
    for entry in &entries {
        for width in [1usize, 5, 9, 17, 40] {
            for row in compact(entry, width) {
                // The marker is at least as wide as the narrowest budget.
                assert!(row.width() <= width.max(5), "{width}: {row:?}");
            }
        }
    }
}

#[test]
fn read_shows_the_number_of_lines_read() {
    let read = |output: &str| compact(&call("read", r#"{"path":"a.rs"}"#, output), 80);
    assert_eq!(
        read("one\ntwo\nthree\n"),
        ["⏺ read(a.rs)", "  ⎿ Read 3 lines"]
    );
    assert_eq!(read("only")[1], "  ⎿ Read 1 line");
    assert_eq!(read("")[1], "  ⎿ Read 0 lines");
    let truncated =
        "a\nb\n[truncated: 90 bytes omitted; continue with offset 3, limit 0, character_offset 4]";
    assert_eq!(read(truncated)[1], "  ⎿ Read 2 lines");
}

#[test]
fn plan_skill_and_model_calls_keep_a_single_summary_row() {
    assert_eq!(
        compact(&call("update_plan", "{}", "Plan updated: 1 of 2\nmore"), 80),
        ["⏺ update_plan", "  ⎿ Plan updated: 1 of 2"]
    );
    assert_eq!(
        compact(&call("skill", r#"{"name":"review"}"#, "secret body"), 80),
        ["⏺ skill(review)", "  ⎿ review · completed"]
    );
    assert_eq!(
        compact(
            &call("list_models", "{}", "m/a\nm/b\n[catalog truncated]"),
            80
        ),
        ["⏺ list_models", "  ⎿ 2 models shown"]
    );
}

#[test]
fn a_running_call_shows_running_and_no_output() {
    let mut running = call("bash", r#"{"command":"sleep 9"}"#, "partial");
    running.tool_done = false;
    assert_eq!(compact(&running, 80), ["⏺ bash(sleep 9)", "  ⎿ running"]);
}

#[test]
fn other_tools_show_four_lines_and_skip_blank_ones() {
    let output = "a\n\n   \nb\nc\nd\ne\nf";
    assert_eq!(
        compact(&call("find", r#"{"pattern":"*"}"#, output), 80),
        [
            "⏺ find(\"*\")",
            "  ⎿ a",
            "    b",
            "    c",
            "    d",
            "    … +2 lines (Ctrl+O)"
        ]
    );
    assert_eq!(
        compact(&call("web_search", r#"{"query":"q"}"#, " \n"), 80)[1],
        "  ⎿ (No output)"
    );
}

#[test]
fn two_adjacent_successful_calls_are_separate_blocks_without_a_run_summary() {
    let entries = [
        call("read", r#"{"path":"a.rs"}"#, "x\ny"),
        call("read", r#"{"path":"b.rs"}"#, "z"),
    ];
    let rendered: Vec<String> = lines(&entries, false, 80).iter().map(row_text).collect();
    assert_eq!(
        rendered,
        [
            "⏺ read(a.rs)",
            "  ⎿ Read 2 lines",
            "",
            "⏺ read(b.rs)",
            "  ⎿ Read 1 line",
        ]
    );
}

#[test]
fn the_detailed_view_of_an_edit_is_unchanged() {
    let rendered: Vec<String> = entry_lines(
        &call(
            "edit",
            r#"{"path":"a"}"#,
            "edited a\n@@ -1,1 +1,1 @@\n-x\n+y",
        ),
        true,
        80,
    )
    .iter()
    .map(row_text)
    .collect();
    assert_eq!(rendered[0], "⏺ edit (t1, provider: call-1)");
    assert!(
        rendered.contains(&"    @@ -1,1 +1,1 @@".to_string()),
        "{rendered:?}"
    );
    assert!(
        !rendered.iter().any(|row| row.contains("Added")),
        "{rendered:?}"
    );
}

#[test]
fn diff_rows_number_each_kind_from_the_hunk_header() {
    let diff =
        diff_rows::parse("@@ -5,3 +7,3 @@\n a\n-b\n+c\n d\n\\ No newline at end of file").unwrap();
    let numbers: Vec<_> = diff.rows.iter().map(|row| (row.kind, row.number)).collect();
    use diff_rows::RowKind::*;
    assert_eq!(
        numbers,
        [
            (Context, Some(7)),
            (Removed, Some(6)),
            (Added, Some(8)),
            (Context, Some(9)),
            (Note, None)
        ]
    );
    assert_eq!((diff.added, diff.removed), (1, 1));
    assert!(diff_rows::parse("(no textual changes)").is_none());
}

#[test]
fn diff_row_numbers_align_to_the_widest_shown_number() {
    let diff = diff_rows::parse("@@ -8,1 +8,2 @@\n a\n+b\n+c").unwrap();
    let shown = diff_rows::format_rows(&diff.rows);
    assert_eq!(shown[0].1, " 8   a");
    assert_eq!(shown[2].1, "10 + c");
    // Only the rows passed in decide the width.
    assert_eq!(diff_rows::format_rows(&diff.rows[..2])[0].1, "8   a");
}

const LOG: &str = ".otto/tool-output/session/0123456789abcdef0123456789abcdef.log";

/// The layout `format_result` in `bash/execute.rs` writes: `render` of both
/// streams, then the summary, with a stream that exceeded its limit.
fn truncated_output(exit: &str) -> String {
    let stream = |name: &str, head: &str, tail: &str| {
        format!(
            "{name}:\n{head}\n[truncated: 9000 bytes omitted]\n{tail}\noutput_bytes: 9100\nfull_output: {LOG}"
        )
    };
    format!(
        "{}\n{}\n{exit}",
        stream("stdout", "head out", "tail out"),
        stream("stderr", "head err", "tail err")
    )
}

fn assert_no_log_leak(rows: &[String]) {
    let text = rows.join("\n");
    for forbidden in ["full_output", "output_bytes", "_log:", LOG] {
        assert!(!text.contains(forbidden), "{forbidden}: {text}");
    }
}

#[test]
fn truncated_bash_output_never_shows_the_log_path_on_success() {
    let output =
        truncated_output("stdout_bytes: 9100\nstdout_log: x\nstderr_bytes: 9100\nexit_code: 0");
    let rendered = compact(&call("bash", r#"{"command":"noisy"}"#, &output), 120);
    assert_no_log_leak(&rendered);
    assert_eq!(
        rendered,
        [
            "⏺ bash(noisy)",
            "  ⎿ exit_code: 0",
            "    head out",
            "    [truncated: 9000 bytes omitted]",
            "    tail out",
            "    head err",
            "    … +2 lines (Ctrl+O)",
        ]
    );
}

#[test]
fn truncated_bash_output_never_shows_the_log_path_on_failure() {
    let output = truncated_output("exit_code: 3");
    let mut failed = call("bash", r#"{"command":"noisy"}"#, &output);
    failed.tool_error = true;
    let rendered = compact(&failed, 120);
    assert_no_log_leak(&rendered);
    assert_eq!(
        rendered,
        [
            "⏺ bash(noisy)",
            "  ⎿ error · exit_code: 3",
            "    head err",
            "    [truncated: 9000 bytes omitted]",
            "    tail err",
            "    head out",
            "    … +2 lines (Ctrl+O)",
        ]
    );
    let unavailable = output.replace(
        &format!("full_output: {LOG}"),
        "full_output: unavailable (log storage failed)",
    );
    assert_no_log_leak(&compact(
        &call("bash", r#"{"command":"noisy"}"#, &unavailable),
        120,
    ));
}

/// What session history stores for a bash result: the metadata-only summary.
const STORED: &str = "stdout_bytes: 12\nstdout_log: .otto/tool-output/session/0123456789abcdef0123456789abcdef.log\nstderr_bytes: 0\n\nexit_code: 0";

#[test]
fn a_stored_bash_result_shows_the_byte_counts_and_not_the_log_path() {
    let rendered = compact(&call("bash", r#"{"command":"echo hi"}"#, STORED), 80);
    assert_eq!(
        rendered,
        [
            "⏺ bash(echo hi)",
            "  ⎿ exit_code: 0",
            "    stdout 12 bytes · stderr 0 bytes",
        ]
    );
    let mut failed = call(
        "bash",
        r#"{"command":"false"}"#,
        &STORED.replace("exit_code: 0", "exit_code: 1"),
    );
    failed.tool_error = true;
    assert_eq!(
        compact(&failed, 80),
        [
            "⏺ bash(false)",
            "  ⎿ error · exit_code: 1",
            "    stdout 12 bytes · stderr 0 bytes"
        ]
    );
    let empty = "stdout_bytes: 0\nstderr_bytes: 0\n\nexit_code: 0";
    assert_eq!(
        compact(&call("bash", r#"{"command":"true"}"#, empty), 80)[2],
        "    (No output)"
    );
    let one = "stdout_bytes: 0\nstderr_bytes: 1\nstderr_log: p\n\nexit_code: 0";
    assert_eq!(
        compact(&call("bash", r#"{"command":"x"}"#, one), 80)[2],
        "    stdout 0 bytes · stderr 1 byte"
    );
}

#[test]
fn a_resumed_session_renders_the_stored_bash_result() {
    use otto_core::model::{Block, BlockType, Message, Role};
    let history = [
        Message {
            role: Role::Assistant,
            blocks: vec![Block {
                block_type: BlockType::ToolCall,
                tool_call_id: "call-1".into(),
                tool_name: "bash".into(),
                arguments: serde_json::value::RawValue::from_string(
                    r#"{"command":"echo hi"}"#.into(),
                )
                .ok(),
                ..Block::default()
            }],
            ..Message::default()
        },
        Message {
            role: Role::Tool,
            blocks: vec![Block {
                block_type: BlockType::ToolResult,
                tool_call_id: "call-1".into(),
                tool_name: "bash".into(),
                text: STORED.into(),
                ..Block::default()
            }],
            ..Message::default()
        },
    ];
    let (entries, _) = super::super::entries::entries_from_history(&history);
    let rendered: Vec<String> = lines(&entries, false, 80).iter().map(row_text).collect();
    assert_eq!(
        rendered,
        [
            "⏺ bash(echo hi)",
            "  ⎿ exit_code: 0",
            "    stdout 12 bytes · stderr 0 bytes",
        ]
    );
}
