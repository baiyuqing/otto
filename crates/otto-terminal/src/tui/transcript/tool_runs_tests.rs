use super::render_cache::RenderCache;
use super::*;
use unicode_width::UnicodeWidthStr;

fn success(name: &str) -> Entry {
    Entry {
        kind: Some(EntryKind::Tool),
        tool_name: name.into(),
        tool_args: r#"{"path":"src/example.rs"}"#.into(),
        tool_output: format!("{name} original result"),
        tool_done: true,
        ..Entry::default()
    }
}

fn text(rows: &[Line<'_>]) -> String {
    rows.iter()
        .map(|row| {
            row.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn successful_run_is_one_discoverable_line_and_details_restore_originals() {
    let entries = vec![success("read"), success("grep"), success("find")];
    let original = entries.clone();
    let folded = lines(&entries, false, 80);
    assert_eq!(folded.len(), 1);
    assert_eq!(text(&folded), "3 tools completed · Ctrl+O to expand");
    let expanded = lines(&entries, true, 80);
    for name in ["read", "grep", "find"] {
        assert!(text(&expanded).contains(&format!("{name} original result")));
    }
    assert_eq!(lines(&entries, false, 80), folded);
    assert_eq!(entries, original);
    // A singleton keeps its action/target/result instead of becoming a run.
    assert!(text(&lines(&entries[..1], false, 80)).contains("src/example.rs"));
    for width in [0, 1, 4, 12, 32] {
        let rendered = lines(&entries, false, width);
        assert_eq!(rendered.len(), 1);
        assert!(text(&rendered).width() <= width);
    }
}

#[test]
fn exceptional_states_break_runs_and_keep_target_and_reason() {
    let mut failed = success("read");
    failed.tool_error = true;
    failed.tool_output = "permission denied".into();
    let mut disposition_error = failed.clone();
    disposition_error.tool_error = false;
    disposition_error.disposition = Some(OperationDisposition::Error);
    let mut running = success("read");
    running.tool_done = false;
    let mut cancelled = success("read");
    cancelled.disposition = Some(OperationDisposition::Cancelled);
    let mut unknown = success("read");
    unknown.effect_certainty = Some(EffectCertainty::Unknown);
    let mut not_started = success("read");
    not_started.effect_certainty = Some(EffectCertainty::NotStarted);
    for exceptional in [
        failed,
        disposition_error,
        running,
        cancelled,
        unknown,
        not_started,
    ] {
        let entries = vec![
            success("grep"),
            success("find"),
            exceptional.clone(),
            success("ls"),
            success("read"),
        ];
        let rendered = text(&lines(&entries, false, 120));
        assert_eq!(
            rendered.matches("2 tools completed").count(),
            2,
            "{rendered}"
        );
        let visible = text(&entry_lines(&exceptional, false, 120));
        assert!(rendered.contains(&visible), "{rendered}");
        assert!(visible.contains("src/example.rs"));
        if exceptional.tool_error || exceptional.disposition == Some(OperationDisposition::Error) {
            assert!(visible.contains("permission denied"), "{visible}");
            assert!(visible.contains("error"), "{visible}");
        }
    }
}

#[test]
fn cache_windows_match_rendering_when_runs_grow_split_and_toggle() {
    let mut entries = vec![success("read"), success("grep")];
    let mut cache = RenderCache::default();
    for step in 0..6 {
        match step {
            1 => entries.push(success("find")),
            2 => entries[1].tool_done = false,
            3 => entries[1].tool_error = true,
            4 => {
                entries[1].tool_done = true;
                entries[1].tool_error = false;
            }
            5 => entries.insert(
                1,
                Entry {
                    kind: Some(EntryKind::Assistant),
                    raw: "reply".into(),
                    ..Entry::default()
                },
            ),
            _ => {}
        }
        for details in [false, true, false] {
            for width in [1, 24, 100] {
                cache.sync(&entries, details, width);
                let expected = lines(&entries, details, width);
                assert_eq!(cache.row_count(), expected.len());
                for start in 0..=expected.len() {
                    for end in start..=expected.len() {
                        assert_eq!(cache.rows(start..end), expected[start..end]);
                    }
                }
            }
        }
    }
}
