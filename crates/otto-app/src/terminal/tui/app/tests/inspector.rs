use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

fn key(app: &mut App, remote: &Remote, code: KeyCode) {
    let cancel = Default::default();
    let action = app.handle_key(
        KeyEvent::new(code, KeyModifiers::NONE),
        &Backend::Attach(remote),
        &cancel,
    );
    assert!(action.is_none());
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
fn inspector_routes_tabs_drilldown_and_preserves_draft() {
    let (mut app, remote) = app();
    app.composer.set_input("draft untouched");
    app.entries = vec![
        Entry {
            kind: Some(EntryKind::User),
            raw: "user payload".into(),
            ..Entry::default()
        },
        Entry {
            kind: Some(EntryKind::Tool),
            tool_name: "read".into(),
            tool_args: "arguments".into(),
            tool_output: "result payload".into(),
            tool_done: true,
            ..Entry::default()
        },
    ];
    key(&mut app, &remote, KeyCode::F(5));
    assert_eq!(app.surfaces.top().unwrap().model.key(), "session-inspector");
    let cancel = Default::default();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &Backend::Attach(&remote),
        &cancel,
    );
    app.insert_text("not a draft edit");
    assert_eq!(
        app.composer.input.iter().collect::<String>(),
        "draft untouched"
    );
    assert!(render(&mut app, 140).contains("Session Inspector"));
    key(&mut app, &remote, KeyCode::Tab);
    let view = app.active_view().unwrap();
    assert!(view.description.contains("not historical"));
    assert_eq!(view.rows.len(), 3);
    assert_eq!(view.rows[2].cells[1], "Tool result");
    let wide = render(&mut app, 140);
    assert!(wide.contains("Detail preview"));
    assert!(wide.contains("user payload"));
    let narrow = render(&mut app, 80);
    assert!(!narrow.contains("Detail preview"));
    key(&mut app, &remote, KeyCode::Enter);
    assert_eq!(
        app.surfaces.top().unwrap().model.flow_key(),
        "session-inspector"
    );
    key(&mut app, &remote, KeyCode::F(5));
    assert!(!app.has_surface());
    assert_eq!(
        app.composer.input.iter().collect::<String>(),
        "draft untouched"
    );
}

#[test]
fn inspector_does_not_cover_existing_modal_and_updates_current_transcript() {
    let (mut app, remote) = app();
    app.transition(
        0,
        Transition::Push(probe(
            "modal",
            View::default(),
            Arc::new(AtomicUsize::new(0)),
        )),
    );
    key(&mut app, &remote, KeyCode::F(5));
    assert_eq!(app.surfaces.top().unwrap().model.key(), "modal");
    key(&mut app, &remote, KeyCode::Esc);
    key(&mut app, &remote, KeyCode::F(5));
    key(&mut app, &remote, KeyCode::BackTab);
    assert!(
        app.active_view()
            .unwrap()
            .document
            .contains("No transcript")
    );
    app.entries.push(Entry {
        kind: Some(EntryKind::Assistant),
        raw: "live update".into(),
        ..Entry::default()
    });
    assert!(render(&mut app, 120).contains("live update"));
    key(&mut app, &remote, KeyCode::Esc);
    assert!(!app.has_surface());
}
