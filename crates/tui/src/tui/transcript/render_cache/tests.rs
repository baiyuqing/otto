use std::time::Instant;

use super::*;
use crate::tui::entries::EntryKind;
use crate::tui::transcript;

fn text_entry(id: &str, kind: EntryKind, raw: &str) -> Entry {
    Entry {
        id: id.to_string(),
        kind: Some(kind),
        raw: raw.to_string(),
        ..Entry::default()
    }
}

fn tool_entry(id: &str, done: bool) -> Entry {
    Entry {
        id: id.to_string(),
        kind: Some(EntryKind::Tool),
        tool_call_id: "call-1".to_string(),
        tool_name: "read".to_string(),
        tool_args: r#"{"path":"src/main.rs"}"#.to_string(),
        tool_output: if done {
            "line one\nline two".into()
        } else {
            String::new()
        },
        tool_done: done,
        ..Entry::default()
    }
}

fn approval_entry() -> Entry {
    Entry {
        id: "approval-entry".to_string(),
        approval: Some(otto_core::approval::Request {
            options: Vec::new(),
            schema_version: 1,
            id: "approval-1".into(),
            revision: 1,
            kind: otto_core::approval::Kind::Confirmation,
            authority: otto_core::approval::Authority::Consent,
            scope: otto_core::approval::Scope {
                workspace: "/work".into(),
                session_id: "session".into(),
                task_id: String::new(),
                run_id: String::new(),
            },
            presentation_origin: String::new(),
            subject: otto_core::approval::Subject {
                tool_call_id: String::new(),
                source: "conversation".into(),
                id: "plan".into(),
                version: "1".into(),
                details: "Review the implementation plan".into(),
            },
            title: "Approve implementation".into(),
            reason: "Before editing".into(),
            persistent: false,
            blocking: true,
            created_at: 1,
            expires_at: None,
            state: otto_core::approval::State::Pending,
            decision: None,
            application: otto_core::approval::ApplicationState::NotRequired,
            application_error: String::new(),
            review: None,
        }),
        ..Entry::default()
    }
}

#[test]
fn markdown_table_resize_reflows_cache_and_keeps_copied_content() {
    use crate::tui::gutter::strip_gutters;
    use unicode_width::UnicodeWidthStr;

    let entries = vec![text_entry(
        "table",
        EntryKind::Assistant,
        "| 元素 | Description |\n|---|---|\n| 中文 | abcdefghijklmnopqrstuvwxyz |",
    )];
    let mut cache = RenderCache::default();
    let mut row_counts = Vec::new();
    for width in [64, 24, 64] {
        cache.sync(&entries, false, width);
        let lines = cache.rows(0..cache.row_count());
        assert_eq!(lines, transcript::lines(&entries, false, width));
        let rows: Vec<String> = lines.iter().map(ToString::to_string).collect();
        assert!(rows.iter().all(|row| row.width() <= width));
        let copied = strip_gutters(&rows.join("\n"));
        assert!(!copied.contains('⏺'));
        assert!(copied.contains("中文"));
        let letters: String = copied.chars().filter(char::is_ascii_lowercase).collect();
        assert!(letters.contains("abcdefghijklmnopqrstuvwxyz"), "{copied}");
        row_counts.push(lines.len());
    }
    assert!(row_counts[1] > row_counts[0]);
    assert_eq!(row_counts[0], row_counts[2]);
}

/// Syncs `cache` and asserts every row, including span styles, equals the
/// pure function's output.
fn sync_and_compare(cache: &mut RenderCache, entries: &[Entry], details: bool, width: usize) {
    cache.sync(entries, details, width);
    let expected = transcript::lines(entries, details, width);
    assert_eq!(cache.row_count(), expected.len());
    assert_eq!(cache.rows(0..cache.row_count()), expected);
}

#[test]
fn cached_rows_equal_the_pure_function_through_mutations() {
    let mut cache = RenderCache::default();
    let mut entries: Vec<Entry> = Vec::new();
    sync_and_compare(&mut cache, &entries, false, 40);

    entries.push(text_entry(
        "u1",
        EntryKind::User,
        "hello there\nsecond line",
    ));
    sync_and_compare(&mut cache, &entries, false, 40);

    entries.push(text_entry("a1", EntryKind::Assistant, "# Title\n\nfirst"));
    sync_and_compare(&mut cache, &entries, false, 40);
    for chunk in [
        " **bold** words that wrap around the width",
        "\n\n- item",
        "\n```rust\nlet x = 1;\n```",
    ] {
        entries[1].raw.push_str(chunk);
        sync_and_compare(&mut cache, &entries, false, 40);
    }

    entries.push(tool_entry("t1", false));
    sync_and_compare(&mut cache, &entries, false, 40);
    entries[2].tool_output = "line one\nline two".into();
    entries[2].tool_done = true;
    sync_and_compare(&mut cache, &entries, false, 40);
    sync_and_compare(&mut cache, &entries, true, 40);
    sync_and_compare(&mut cache, &entries, false, 40);

    entries.insert(1, approval_entry());
    sync_and_compare(&mut cache, &entries, false, 40);

    // Empty rendering between two non-empty entries adds no row or separator.
    entries.insert(2, text_entry("empty", EntryKind::Assistant, ""));
    sync_and_compare(&mut cache, &entries, false, 40);

    sync_and_compare(&mut cache, &entries, false, 17);
    sync_and_compare(&mut cache, &entries, false, 80);

    entries.truncate(2);
    sync_and_compare(&mut cache, &entries, false, 80);
    entries = vec![text_entry("only", EntryKind::System, "short")];
    sync_and_compare(&mut cache, &entries, false, 80);
    entries.clear();
    sync_and_compare(&mut cache, &entries, false, 80);
}

#[test]
fn only_empty_entries_render_no_rows() {
    let mut cache = RenderCache::default();
    let entries = vec![
        text_entry("a", EntryKind::Assistant, ""),
        text_entry("b", EntryKind::User, ""),
    ];
    sync_and_compare(&mut cache, &entries, false, 40);
    assert_eq!(cache.row_count(), 0);
}

#[test]
fn partial_windows_equal_slices_of_the_full_list() {
    let mut cache = RenderCache::default();
    let entries = vec![
        text_entry("u1", EntryKind::User, "one\ntwo\nthree"),
        text_entry("empty", EntryKind::Assistant, ""),
        text_entry("a1", EntryKind::Assistant, "alpha\n\nbeta\n\ngamma"),
        tool_entry("t1", true),
        text_entry("e1", EntryKind::Error, "boom"),
    ];
    cache.sync(&entries, false, 30);
    let full = transcript::lines(&entries, false, 30);
    let total = full.len();
    assert!(total > 12);
    let ranges = [
        0..0,
        0..1,
        0..total,
        1..4,
        2..9,
        3..4,
        total - 1..total,
        total - 3..total + 10,
        5..total + 100,
        total..total + 5,
        total + 5..total + 9,
        Range { start: 7, end: 3 },
    ];
    for range in ranges {
        let expected: Vec<Line<'static>> = full
            .iter()
            .skip(range.start)
            .take(range.end.saturating_sub(range.start))
            .cloned()
            .collect();
        assert_eq!(cache.rows(range.clone()), expected, "range {range:?}");
    }
    // Every window of height 4 matches, which crosses each separator.
    for start in 0..total {
        let expected: Vec<Line<'static>> = full.iter().skip(start).take(4).cloned().collect();
        assert_eq!(cache.rows(start..start + 4), expected, "start {start}");
    }
}

#[test]
fn unchanged_entries_are_not_rendered_again() {
    let mut cache = RenderCache::default();
    let mut entries = vec![
        text_entry("u1", EntryKind::User, "hi"),
        text_entry("a1", EntryKind::Assistant, "reply"),
        tool_entry("t1", true),
    ];
    cache.sync(&entries, false, 40);
    assert_eq!(cache.rendered_count(), 3);

    cache.sync(&entries, false, 40);
    assert_eq!(cache.rendered_count(), 3, "identical input re-rendered");

    entries[1].raw.push_str(" and more");
    cache.sync(&entries, false, 40);
    assert_eq!(
        cache.rendered_count(),
        4,
        "only the appended entry re-renders"
    );

    cache.sync(&entries, false, 41);
    assert_eq!(
        cache.rendered_count(),
        7,
        "a width change re-renders every entry"
    );

    cache.sync(&entries, true, 41);
    assert_eq!(
        cache.rendered_count(),
        10,
        "a details toggle re-renders every entry"
    );

    entries.truncate(2);
    cache.sync(&entries, true, 41);
    assert_eq!(cache.rendered_count(), 10, "truncation re-renders nothing");
}

#[test]
fn a_running_tool_entry_is_rendered_on_every_sync() {
    let mut cache = RenderCache::default();
    let mut running = tool_entry("t1", false);
    running.tool_started = Some(Instant::now());
    let mut entries = vec![text_entry("u1", EntryKind::User, "hi"), running];
    cache.sync(&entries, false, 40);
    assert_eq!(cache.rendered_count(), 2);
    cache.sync(&entries, false, 40);
    assert_eq!(
        cache.rendered_count(),
        3,
        "only the running tool re-renders"
    );
    cache.sync(&entries, true, 40);
    cache.sync(&entries, true, 40);
    assert_eq!(cache.rendered_count(), 6);

    // Once the elapsed time is recorded the entry no longer reads the clock.
    entries[1].tool_elapsed = Some(std::time::Duration::from_millis(1500));
    entries[1].tool_done = true;
    cache.sync(&entries, true, 40);
    let after_finish = cache.rendered_count();
    cache.sync(&entries, true, 40);
    assert_eq!(cache.rendered_count(), after_finish);
}

#[test]
fn approval_entries_between_tool_calls_keep_cache_rows_equal_to_the_renderer() {
    let mut approval = approval_entry();
    approval.kind = Some(EntryKind::Tool);
    approval.tool_done = true;
    let entries = vec![
        tool_entry("a", true),
        tool_entry("b", true),
        approval,
        tool_entry("c", true),
        tool_entry("d", true),
    ];
    let mut cache = RenderCache::default();
    for details in [false, true, false] {
        sync_and_compare(&mut cache, &entries, details, 100);
        let rendered = cache.rows(0..cache.row_count());
        let text = rendered
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Approve implementation"), "{text}");
        assert!(!text.contains("tools completed"), "{text}");
    }
}

fn bash_entry(id: &str, output: &str) -> Entry {
    Entry {
        id: id.to_string(),
        kind: Some(EntryKind::Tool),
        tool_name: "bash".to_string(),
        tool_args: r#"{"command":"make test"}"#.to_string(),
        tool_output: output.to_string(),
        tool_done: true,
        ..Entry::default()
    }
}

fn edit_entry(id: &str) -> Entry {
    Entry {
        id: id.to_string(),
        kind: Some(EntryKind::Tool),
        tool_name: "edit".to_string(),
        tool_args: r#"{"path":"src/a.rs"}"#.to_string(),
        tool_output: "edited src/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n@@ -9,1 +9,1 @@\n-x\n+y"
            .to_string(),
        tool_done: true,
        ..Entry::default()
    }
}

#[test]
fn cache_windows_match_the_renderer_for_a_mixed_transcript_with_tall_tool_blocks() {
    let mut entries = vec![
        text_entry("u1", EntryKind::User, "go"),
        edit_entry("e1"),
        bash_entry("b1", "stdout:\n1\n2\n3\n4\n5\n6\n\nstderr:\n\nexit_code: 0"),
        tool_entry("t1", true),
        text_entry("empty", EntryKind::Assistant, ""),
        text_entry("a1", EntryKind::Assistant, "done"),
    ];
    let mut cache = RenderCache::default();
    for step in 0..3 {
        match step {
            1 => entries[2].tool_done = false,
            2 => entries[2].tool_output.push_str("\nmore"),
            _ => {}
        }
        for details in [false, true] {
            for width in [1, 20, 80] {
                cache.sync(&entries, details, width);
                let expected = transcript::lines(&entries, details, width);
                assert_eq!(cache.row_count(), expected.len());
                for start in 0..=expected.len() {
                    for end in start..=expected.len() {
                        assert_eq!(cache.rows(start..end), expected[start..end]);
                    }
                }
            }
        }
    }
    // user 1 + edit (header, summary, 6 diff rows) 8 + running bash 2 +
    // read 2 + reply 1, plus 4 separator rows; the empty entry adds neither
    // rows nor a separator.
    cache.sync(&entries, false, 80);
    assert_eq!(cache.row_count(), 1 + 8 + 2 + 2 + 1 + 4);
}
