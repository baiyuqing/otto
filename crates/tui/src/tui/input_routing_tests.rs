//! Observer binding validation before the terminal is entered, mouse focus on
//! surfaces, and tool-hint activation by press and release.

use ratatui::backend::TestBackend;
use ratatui::layout::{Position, Rect};
use unicode_width::UnicodeWidthStr;

use super::*;

/// A view with one field and two actions; [`interaction::State::new`] focuses
/// its field.
fn form_view() -> interaction::View {
    interaction::View {
        title: "Form".into(),
        fields: vec![interaction::Field {
            id: "name".into(),
            label: "Name".into(),
            ..Default::default()
        }],
        actions: vec![
            interaction::Action {
                id: "save".into(),
                enabled: true,
                ..Default::default()
            },
            interaction::Action {
                id: "cancel".into(),
                enabled: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

fn form_geometry() -> widgets::Geometry {
    widgets::Geometry {
        rows: Some(Rect::new(0, 2, 40, 3)),
        fields: vec![("name".into(), Rect::new(0, 6, 40, 1))],
        actions: vec![
            ("save".into(), Rect::new(0, 8, 10, 1)),
            ("cancel".into(), Rect::new(12, 8, 10, 1)),
        ],
        ..Default::default()
    }
}

#[tokio::test]
async fn invalid_observer_bindings_are_rejected_before_the_terminal_is_entered() {
    let bindings = otto_config::ui::ObserverBindings {
        toggle: String::new(),
        open: String::new(),
        back: String::new(),
    };
    // The call below returns before `ratatui::try_init` only because parsing
    // fails; check that first so this test never enters raw mode.
    assert_eq!(
        observer::bindings::Bindings::parse(&bindings)
            .err()
            .as_deref(),
        Some("ui.observer needs a toggle, or both open and back bindings")
    );
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller =
        Arc::new(otto_controller::fixtures::controller(workspace.path(), sessions.path()).await);
    let result = run_with_observer_bindings(
        &controller,
        &CancellationToken::new(),
        &bindings,
        Default::default(),
    )
    .await;
    match result {
        Err(ReplError::Input(message)) => assert_eq!(
            message,
            "ui.observer needs a toggle, or both open and back bindings"
        ),
        other => panic!("expected the binding error, got {other:?}"),
    }
}

#[test]
fn a_click_focuses_the_rows_field_or_action_under_the_pointer() {
    let view = form_view();
    let geometry = form_geometry();
    let mut state = interaction::State::new(&view);
    assert_eq!(state.focus, interaction::Focus::Field("name".into()));
    assert_eq!(state.selected_action.as_deref(), Some("save"));

    focus_surface_state(&mut state, &geometry, Position::new(14, 8));
    assert_eq!(state.focus, interaction::Focus::Actions);
    assert_eq!(state.selected_action.as_deref(), Some("cancel"));

    focus_surface_state(&mut state, &geometry, Position::new(3, 6));
    assert_eq!(state.focus, interaction::Focus::Field("name".into()));

    focus_surface_state(&mut state, &geometry, Position::new(3, 3));
    assert_eq!(state.focus, interaction::Focus::Rows);

    // Outside every target the focus stays where it was.
    focus_surface_state(&mut state, &geometry, Position::new(39, 20));
    assert_eq!(state.focus, interaction::Focus::Rows);
    assert_eq!(state.selected_action.as_deref(), Some("cancel"));
}

/// On a surface only a press moves the focus; a drag or release over another
/// target leaves it.
#[tokio::test]
async fn a_press_on_a_surface_moves_the_focus_and_a_drag_does_not() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    let view = form_view();
    app.surfaces.push(
        Box::new(features::Document {
            key: "form".into(),
            title: "Form".into(),
            text: String::new(),
        }),
        &view,
    );
    app.geometry = form_geometry();
    let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("terminal");
    let cancel = CancellationToken::new();
    let select = |phase, col, row| TuiEvent::Select { phase, col, row };
    let focus = |app: &mut App| {
        let state = &app.surfaces.top_mut().expect("surface").state;
        (state.focus.clone(), state.selected_action.clone())
    };

    let event = select(DragPhase::Start, 14, 8);
    assert!(
        apply_input(&mut app, &mut terminal, event, &cancel, &backend)
            .await
            .expect("press")
            .is_none()
    );
    assert_eq!(
        focus(&mut app),
        (interaction::Focus::Actions, Some("cancel".into()))
    );

    for phase in [DragPhase::Extend, DragPhase::End] {
        apply_input(
            &mut app,
            &mut terminal,
            select(phase, 3, 6),
            &cancel,
            &backend,
        )
        .await
        .expect("drag");
        assert_eq!(
            focus(&mut app),
            (interaction::Focus::Actions, Some("cancel".into())),
            "{phase:?} over the field"
        );
    }

    apply_input(
        &mut app,
        &mut terminal,
        select(DragPhase::Start, 3, 6),
        &cancel,
        &backend,
    )
    .await
    .expect("press");
    assert_eq!(
        focus(&mut app),
        (
            interaction::Focus::Field("name".into()),
            Some("cancel".into())
        )
    );
}

/// The cell of the `(Ctrl+O)` hint after `needle` in the transcript area.
fn hint_cell(terminal: &Terminal<TestBackend>, app: &App, needle: &str) -> (u16, u16) {
    let area = app.transcript_selection.area();
    let buffer = terminal.backend().buffer();
    (area.top()..area.bottom())
        .find_map(|row| {
            let text: String = (area.left()..area.right())
                .filter_map(|col| buffer.cell((col, row)))
                .map(|cell| cell.symbol())
                .collect();
            text.find(needle).map(|byte| {
                let hint = needle.find("(Ctrl+O").expect("hint in needle");
                (area.x + text[..byte + hint].width() as u16, row)
            })
        })
        .expect("hint visible in transcript")
}

#[tokio::test]
async fn clicking_the_unread_banner_resumes_following() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let cancel = CancellationToken::new();
    for i in 0..50 {
        app.push_system(format!("history {i}"));
    }
    redraw(&mut terminal, &mut app).unwrap();
    app.scroll_wheel(true);
    app.push_system("latest");
    redraw(&mut terminal, &mut app).unwrap();
    let banner = app.unread_banner;
    assert!(banner.width > 0);
    for phase in [DragPhase::Start, DragPhase::End] {
        assert!(app.scroll.is_some());
        let event = TuiEvent::Select {
            phase,
            col: banner.x,
            row: banner.y,
        };
        apply_input(&mut app, &mut terminal, event, &cancel, &backend)
            .await
            .unwrap();
    }
    assert!(app.scroll.is_none());
    assert!(!app.new_messages);
}

/// A release over a hint toggles details only after a press on the same
/// hint. A release without that press, as after a drag that started before
/// Otto was listening, changes nothing and copies nothing.
#[tokio::test]
async fn a_release_on_a_tool_hint_without_its_press_does_not_toggle_details() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    app.entries = vec![entries::Entry {
        kind: Some(entries::EntryKind::Tool),
        tool_name: "bash".into(),
        tool_done: true,
        tool_output: "one\ntwo\nthree\nfour\nfive\nsix".into(),
        ..Default::default()
    }];
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
    let cancel = CancellationToken::new();
    redraw(&mut terminal, &mut app).expect("draw");
    let (col, row) = hint_cell(&terminal, &app, "… +2 lines (Ctrl+O)");
    let select = |phase| TuiEvent::Select { phase, col, row };

    apply_input(
        &mut app,
        &mut terminal,
        select(DragPhase::End),
        &cancel,
        &backend,
    )
    .await
    .expect("release");
    assert!(!app.show_details, "a release alone does not activate");
    assert_eq!(app.hint_press, None);
    assert!(app.selection.is_none());

    apply_input(
        &mut app,
        &mut terminal,
        select(DragPhase::Start),
        &cancel,
        &backend,
    )
    .await
    .expect("press");
    assert!(!app.show_details, "the press alone does not activate");
    assert_eq!(app.hint_press, Some((col, row)));
    apply_input(
        &mut app,
        &mut terminal,
        select(DragPhase::End),
        &cancel,
        &backend,
    )
    .await
    .expect("release");
    assert!(app.show_details, "a press and release on the hint toggles");
    assert_eq!(app.hint_press, None);
}

/// Popup text is selectable: a drag over a document copies its text without
/// the frame, and a press outside the popup selects nothing.
#[tokio::test]
async fn a_drag_over_a_popup_document_copies_its_text() {
    const ID: &str = "sess-0123456789abcdef";
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    let text = format!("Session ID: {ID}");
    let view = interaction::View {
        title: "Session".into(),
        document: text.clone(),
        ..Default::default()
    };
    app.surfaces.push(
        Box::new(features::Document {
            key: "doc".into(),
            title: "Session".into(),
            text: text.clone(),
        }),
        &view,
    );
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).expect("terminal");
    redraw(&mut terminal, &mut app).expect("draw");
    let document = app.geometry.document_text.expect("document text area");
    let (col, row) = (0..20)
        .find_map(|y| {
            let buffer = terminal.backend().buffer();
            let line: String = (0..80).map(|x| buffer[(x, y)].symbol()).collect();
            line.find(ID)
                .map(|at| (UnicodeWidthStr::width(&line[..at]) as u16, y))
        })
        .expect("the popup shows the session id");
    assert!(document.contains(Position::new(col, row)));

    let end = col + ID.len() as u16 - 1;
    apply_selection(&mut app, &mut terminal, DragPhase::Start, col, row).expect("press");
    apply_selection(&mut app, &mut terminal, DragPhase::Extend, end, row).expect("drag");
    let copied =
        apply_selection(&mut app, &mut terminal, DragPhase::End, end, row).expect("release");
    assert_eq!(copied.as_deref(), Some(ID));

    // Dragging past the document frame keeps the border out of the copy.
    apply_selection(&mut app, &mut terminal, DragPhase::Start, document.x, row).expect("press");
    let copied =
        apply_selection(&mut app, &mut terminal, DragPhase::End, 79, row).expect("release");
    assert_eq!(copied.as_deref(), Some(text.as_str()));

    // Outside the popup nothing is selected.
    assert_eq!(
        apply_selection(&mut app, &mut terminal, DragPhase::Start, 0, 0).expect("press"),
        None
    );
    assert_eq!(app.selection, None);
}
