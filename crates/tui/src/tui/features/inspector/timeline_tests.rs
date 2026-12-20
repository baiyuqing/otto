//! The Session Inspector Timeline tab: current transcript entries grouped by
//! user turn, tool calls followed by their results, and drilldown details.
use super::Inspector;
use crate::tui::backend::Request;
use crate::tui::entries::{Entry, EntryKind};
use crate::tui::features::{Presenter, Transition};
use crate::tui::interaction::{Activation, InspectorHeader, Row};

fn entry(kind: Option<EntryKind>, raw: &str) -> Entry {
    Entry {
        kind,
        raw: raw.into(),
        ..Entry::default()
    }
}

fn tool(name: &str, done: bool, output: &str, error: bool) -> Entry {
    Entry {
        kind: Some(EntryKind::Tool),
        tool_name: name.into(),
        tool_args: format!("{{\"target\":\"{name}\"}}"),
        tool_done: done,
        tool_output: output.into(),
        tool_error: error,
        ..Entry::default()
    }
}

fn transcript() -> Vec<Entry> {
    vec![
        entry(Some(EntryKind::User), "first question\nsecond line"),
        entry(Some(EntryKind::Assistant), "answer"),
        entry(Some(EntryKind::Reasoning), "weighing options"),
        tool("bash", true, "a.txt", false),
        entry(Some(EntryKind::Compaction), "summary"),
        entry(Some(EntryKind::Error), "provider failed"),
        // A local command receipt keeps its output in tool_output; it is not
        // a tool call and has no result row.
        Entry {
            tool_output: "remembered 1 record".into(),
            tool_done: true,
            ..entry(Some(EntryKind::LocalCommand), "/remember notes")
        },
        entry(Some(EntryKind::System), "notice"),
        entry(None, "untyped"),
        entry(Some(EntryKind::User), "next"),
        tool("read", false, "", false),
        tool("grep", false, "partial match", false),
        tool("write", true, "", true),
    ]
}

fn row(id: &str, cells: [&str; 3], detail: &str) -> Row {
    Row {
        id: id.into(),
        cells: cells.iter().map(|cell| cell.to_string()).collect(),
        detail: detail.into(),
    }
}

fn timeline(entries: &[Entry]) -> Inspector {
    let mut inspector = Inspector::new(entries);
    inspector.activate(Activation::Action {
        id: "inspector:tab".into(),
        row: None,
        fields: Default::default(),
    });
    inspector
}

#[test]
fn timeline_numbers_turns_names_each_kind_and_adds_result_rows_for_tools() {
    let view = timeline(&transcript()).view();
    assert_eq!(view.title, "Timeline");
    assert_eq!(
        view.description,
        "Current transcript order · not historical provider requests"
    );
    assert_eq!(view.columns, ["Turn", "Kind", "Entry"]);
    assert!(view.collection);
    assert_eq!(view.document, "");
    assert_eq!(
        view.inspector,
        Some(InspectorHeader {
            timeline: true,
            segments: Vec::new(),
        })
    );
    let expected = vec![
        row(
            "entry:0",
            ["1", "User", "first question"],
            "first question\nsecond line",
        ),
        row("entry:1", ["1", "Assistant", "answer"], "answer"),
        row(
            "entry:2",
            ["1", "Reasoning", "weighing options"],
            "weighing options",
        ),
        row(
            "entry:3",
            ["1", "Tool call", "bash"],
            "bash\n{\"target\":\"bash\"}",
        ),
        row("result:3", ["1", "Tool result", "bash"], "a.txt"),
        row("entry:4", ["1", "Compaction", "summary"], "summary"),
        row(
            "entry:5",
            ["1", "Error", "provider failed"],
            "provider failed",
        ),
        row(
            "entry:6",
            ["1", "Local command", "/remember notes"],
            "/remember notes",
        ),
        row("entry:7", ["1", "System", "notice"], "notice"),
        row("entry:8", ["1", "System", "untyped"], "untyped"),
        row("entry:9", ["2", "User", "next"], "next"),
        // A running call without output has no result row yet.
        row(
            "entry:10",
            ["2", "Tool call", "read"],
            "read\n{\"target\":\"read\"}",
        ),
        row(
            "entry:11",
            ["2", "Tool call", "grep"],
            "grep\n{\"target\":\"grep\"}",
        ),
        row("result:11", ["2", "Tool result", "grep"], "partial match"),
        row(
            "entry:12",
            ["2", "Tool call", "write"],
            "write\n{\"target\":\"write\"}",
        ),
        row("result:12", ["2", "Tool error", "write"], ""),
    ];
    assert_eq!(view.rows, expected);
}

#[test]
fn timeline_without_entries_says_so_and_updates_from_the_live_transcript() {
    let mut inspector = timeline(&[]);
    let view = inspector.view();
    assert!(view.rows.is_empty());
    assert_eq!(view.document, "No transcript entries yet.");

    inspector.transcript(&[entry(Some(EntryKind::User), "hello")]);
    let view = inspector.view();
    assert_eq!(
        view.rows,
        vec![row("entry:0", ["1", "User", "hello"], "hello")]
    );
    assert_eq!(view.document, "");
}

#[test]
fn timeline_enter_opens_the_selected_row_as_an_inspector_detail() {
    let mut inspector = timeline(&transcript());
    for (id, title, text) in [
        ("entry:9", "2 · User · next", "next"),
        ("result:3", "1 · Tool result · bash", "a.txt"),
    ] {
        let Transition::Push(detail) = inspector.activate(Activation::Open(id.into())) else {
            panic!("{id} opens a detail document");
        };
        assert_eq!(detail.key(), "session-inspector:detail");
        assert_eq!(detail.flow_key(), "session-inspector");
        let view = detail.view();
        assert_eq!(view.title, title);
        assert_eq!(view.document, text);
    }
    assert!(matches!(
        inspector.activate(Activation::Open("entry:99".into())),
        Transition::Stay
    ));
}

#[test]
fn inspector_requests_a_context_report_when_it_opens() {
    let mut inspector = Inspector::new(&[]);
    assert_eq!(inspector.key(), "session-inspector");
    assert!(matches!(inspector.refresh(), Some(Request::Context)));
    assert!(matches!(inspector.start(), Some(Request::Context)));
}
