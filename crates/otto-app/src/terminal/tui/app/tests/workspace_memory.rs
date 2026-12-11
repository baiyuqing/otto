use super::*;
use crate::terminal::tui::backend::WorkspaceMemoryReply;
use otto_runtime::app::workspace_memory::{
    WorkspaceMemoryPage, WorkspaceMemoryRow, WorkspaceRecent,
};
use ratatui::{Terminal, backend::TestBackend};

const QUERY: &str = "redacted sample query";
const BODY: &str = "sample detail body";
const SENT_AT: i64 = 1_700_000_000_123;

fn snapshot(inventory_state: &str) -> WorkspaceMemoryPage {
    WorkspaceMemoryPage {
        scope: "fictitious-workspace".into(),
        inventory_state: inventory_state.into(),
        hidden_rows: 0,
        strategy: "Built-in: not a keyword search".into(),
        rows: vec![
            WorkspaceMemoryRow {
                id: "r1".into(),
                revision: "2".into(),
                label: "A long fixture label meant to wrap; UTF-8 export".into(),
                status: "Sent revision 1; current revision differs".into(),
            },
            WorkspaceMemoryRow {
                id: "r2".into(),
                revision: "7".into(),
                label: "Metric examples".into(),
                status: "Cannot verify".into(),
            },
        ],
        next_cursor: Some("opaque-page".into()),
        recent: Some(WorkspaceRecent {
            sent_at: SENT_AT,
            query: None, // Stripped before the page reaches the presenter.
            summary: "2 returned; 1 body verified sent".into(),
            position: Some(2),
            rows: vec!["r1: earlier revision sent".into()],
        }),
    }
}

fn local_frontend() -> (App, Remote) {
    // Exercise the real composer and presentation; deliver synthetic replies
    // directly instead of invoking persistence or a provider from these tests.
    let (mut app, remote) = app();
    app.attached = false;
    (app, remote)
}

fn submit(app: &mut App, remote: &Remote, input: &str) -> Option<Action> {
    app.composer.set_input(input);
    app.handle_key(enter(), &Backend::Attach(remote), &CancellationToken::new())
}

fn complete(app: &mut App, ticket: Ticket, reply: WorkspaceMemoryReply) {
    app.apply_completion(Completion {
        mutation: false,
        ticket,
        result: Ok(Reply::WorkspaceMemory(reply)),
    });
}

fn complete_page(app: &mut App, page: WorkspaceMemoryPage, query_available: bool) {
    let (ticket, request) = app.requests.pop().unwrap();
    assert!(matches!(request, Request::WorkspaceMemoryPage(_)));
    complete(
        app,
        ticket,
        WorkspaceMemoryReply::Page {
            page,
            query_available,
        },
    );
}

fn render(app: &mut App, width: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, 32)).unwrap();
    terminal
        .draw(|frame| crate::terminal::tui::render::draw(frame, app))
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn workspace_memory_discovery_and_exact_local_only_dispatch() {
    let (mut app, remote) = local_frontend();
    assert!(submit(&mut app, &remote, "/help").is_none());
    assert!(
        app.active_view()
            .unwrap()
            .document
            .contains("/memory workspace  inspect project memory")
    );
    press(&mut app, &remote, KeyCode::Esc);

    let entry_count = app.entries.len();
    assert!(submit(&mut app, &remote, "/memory workspace extra").is_none());
    assert_eq!(
        app.composer_notice_lines().first().map(String::as_str),
        Some("usage: /memory workspace")
    );
    assert!(!app.has_surface());
    assert!(app.requests.is_empty());
    assert_eq!(app.entries.len(), entry_count);

    app.composer.set_input("/mem");
    assert!(
        app.suggestions()
            .iter()
            .any(|suggestion| suggestion.replacement == "/memory workspace")
    );
    app.composer.set_input("/memory w");
    assert_eq!(app.suggestions()[0].replacement, "/memory workspace");
    press(&mut app, &remote, KeyCode::Tab);
    assert_eq!(
        app.composer.input.iter().collect::<String>(),
        "/memory workspace"
    );
    press(&mut app, &remote, KeyCode::Enter);
    assert_eq!(app.active_view().unwrap().title, "Project memory");
    assert!(matches!(
        app.requests.pop().unwrap().1,
        Request::WorkspaceMemoryPage(None)
    ));
    assert_eq!(app.entries.len(), entry_count);

    let (mut attached, remote) = super::app();
    let entry_count = attached.entries.len();
    attached.composer.set_input("/memory w");
    assert!(attached.suggestions().is_empty());
    assert!(submit(&mut attached, &remote, "/memory workspace").is_none());
    assert!(attached.composer_notice_lines()[0].contains("not with --attach"));
    assert!(!attached.has_surface());
    assert!(attached.requests.is_empty());
    assert_eq!(attached.entries.len(), entry_count);
}

#[test]
fn workspace_memory_two_views_paging_and_fresh_disclosure() {
    let (mut app, remote) = local_frontend();
    let baseline = app.entries.len();
    assert!(submit(&mut app, &remote, "/memory workspace").is_none());
    complete_page(&mut app, snapshot("ready"), true);
    let wide = render(&mut app, 120);
    for expected in [
        "Project memory",
        "Scope: fictitious-workspace",
        "Sent revision 1",
        "/context: repo instructions",
        "2 loaded",
    ] {
        assert!(wide.contains(expected), "missing {expected}");
    }
    let narrow = render(&mut app, 40);
    assert!(
        narrow
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains("Sent revision 1")
    );
    assert!(!wide.contains(QUERY));
    assert!(!wide.contains(BODY));

    press(&mut app, &remote, KeyCode::Enter);
    let (ticket, request) = app.requests.pop().unwrap();
    assert!(
        matches!(request, Request::WorkspaceMemoryDetail { id, revision } if id == "r1" && revision == "2")
    );
    assert!(app.active_view().unwrap().loading);
    complete(
        &mut app,
        ticket,
        WorkspaceMemoryReply::Text(Some(format!("{BODY}\n\u{1b}[31m\u{202e}safe"))),
    );
    let disclosed = render(&mut app, 100);
    assert!(disclosed.contains(BODY));
    assert!(disclosed.contains("\\x1b[31m�safe"));
    assert!(!disclosed.contains(['\u{1b}', '\u{202e}']));
    press(&mut app, &remote, KeyCode::Esc);
    press(&mut app, &remote, KeyCode::Down);
    assert!(!render(&mut app, 100).contains(BODY));
    press(&mut app, &remote, KeyCode::Enter);
    let (ticket, request) = app.requests.pop().unwrap();
    assert!(
        matches!(request, Request::WorkspaceMemoryDetail { id, revision } if id == "r2" && revision == "7")
    );
    complete(&mut app, ticket, WorkspaceMemoryReply::Text(None));
    assert!(
        app.active_view()
            .unwrap()
            .document
            .contains("no longer verifiable")
    );
    assert!(!render(&mut app, 100).contains(BODY));
    press(&mut app, &remote, KeyCode::Esc);

    press(&mut app, &remote, KeyCode::Char('n'));
    assert!(
        matches!(&app.requests.last().unwrap().1, Request::WorkspaceMemoryPage(Some(cursor)) if cursor == "opaque-page")
    );
    assert!(app.active_view().unwrap().rows.is_empty());
    let mut next = snapshot("ready");
    next.next_cursor = None;
    complete_page(&mut app, next, true);
    assert!(app.active_view().unwrap().document.contains("Page 2"));
    press(&mut app, &remote, KeyCode::Char('n'));
    assert!(app.requests.is_empty());
    press(&mut app, &remote, KeyCode::Char('r'));
    assert!(matches!(
        app.requests.last().unwrap().1,
        Request::WorkspaceMemoryPage(None)
    ));
    complete_page(&mut app, snapshot("ready"), true);
    assert!(app.active_view().unwrap().document.contains("Page 1"));

    press(&mut app, &remote, KeyCode::Char('v'));
    let recent = render(&mut app, 100);
    for expected in [
        "Most recent sent request",
        "not a keyword search",
        "#3",
        "r1: earlier revision sent",
    ] {
        assert!(recent.contains(expected), "missing {expected}");
    }
    assert!(!recent.contains(QUERY));
    press(&mut app, &remote, KeyCode::Char('q'));
    let (ticket, request) = app.requests.pop().unwrap();
    assert!(matches!(
        request,
        Request::WorkspaceMemoryQuery { sent_at: SENT_AT }
    ));
    complete(
        &mut app,
        ticket,
        WorkspaceMemoryReply::Text(Some(QUERY.into())),
    );
    assert!(render(&mut app, 100).contains(QUERY));
    press(&mut app, &remote, KeyCode::Esc);
    assert!(!render(&mut app, 100).contains(QUERY));
    press(&mut app, &remote, KeyCode::Char('q'));
    let (late, _) = app.requests.pop().unwrap();
    press(&mut app, &remote, KeyCode::Esc);
    press(&mut app, &remote, KeyCode::Char('r'));
    complete(
        &mut app,
        late,
        WorkspaceMemoryReply::Text(Some(QUERY.into())),
    );
    complete_page(&mut app, snapshot("ready"), false);
    assert!(!render(&mut app, 100).contains(QUERY));
    press(&mut app, &remote, KeyCode::Char('c'));
    assert!(matches!(app.requests.pop().unwrap().1, Request::Context));
    assert_eq!(
        app.entries.len(),
        baseline,
        "the viewer must not create a transcript entry"
    );
}

#[test]
fn workspace_memory_no_snapshot_non_ready_inventory_and_session_switch() {
    let (mut app, remote) = local_frontend();
    assert!(submit(&mut app, &remote, "/memory workspace").is_none());
    let (ticket, _) = app.requests.pop().unwrap();
    complete(
        &mut app,
        ticket,
        WorkspaceMemoryReply::Unavailable("Read failed. Press r to refresh."),
    );
    assert!(
        app.active_view()
            .unwrap()
            .document
            .contains("Press r to refresh")
    );
    press(&mut app, &remote, KeyCode::Char('r'));
    for (state, notice) in [
        ("disabled", "Memory is disabled"),
        ("unsupported", "does not provide project inventory"),
        ("unavailable", "Project inventory is unavailable"),
    ] {
        let mut page = snapshot(state);
        page.recent = None;
        complete_page(&mut app, page, false);
        let view = app.active_view().unwrap();
        assert!(view.document.contains(notice));
        assert!(view.rows.is_empty());
        assert!(!view.actions.iter().any(|a| a.id == "next" && a.enabled));
        press(&mut app, &remote, KeyCode::Char('r'));
    }
    let mut page = snapshot("ready");
    page.rows.clear();
    page.recent = None;
    complete_page(&mut app, page, false);
    assert!(
        app.active_view()
            .unwrap()
            .document
            .contains("No active project records")
    );
    press(&mut app, &remote, KeyCode::Char('v'));
    assert!(
        app.active_view()
            .unwrap()
            .document
            .contains("not restored after restart")
    );
    press(&mut app, &remote, KeyCode::Char('q'));
    assert!(app.requests.is_empty());

    press(&mut app, &remote, KeyCode::Esc);
    assert!(submit(&mut app, &remote, "/memory workspace").is_none());
    assert_eq!(app.active_view().unwrap().title, "Project memory");
    complete_page(&mut app, snapshot("ready"), true);
    press(&mut app, &remote, KeyCode::Enter);
    let (ticket, _) = app.requests.pop().unwrap();
    let info = Info {
        session_id: "new-session".into(),
        ..app.info.clone()
    };
    app.apply_receipt(
        OperationReceipt {
            info,
            message: String::new(),
            history: None,
            prompt: None,
            draft: None,
        },
        false,
    );
    complete(
        &mut app,
        ticket,
        WorkspaceMemoryReply::Text(Some(BODY.into())),
    );
    assert!(!app.has_surface());
    assert!(!render(&mut app, 100).contains(BODY));
}
