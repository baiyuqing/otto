//! Mouse presses on the observer screen: a press on a pane title toggles it,
//! a press inside a pane focuses it, and drags or releases do neither.

use ratatui::{Terminal, backend::TestBackend};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::tui::{
    TuiEvent,
    app::{App, Backend, Screen},
    apply_input,
    attach::Remote,
    selection::DragPhase,
};

fn running(id: &str) -> TaskRow {
    TaskRow {
        task_id: id.into(),
        parent_session: "parent".into(),
        workspace: "/work".into(),
        status: "running".into(),
        ..Default::default()
    }
}

/// Two running panes drawn 12 rows high: a header row, then pane 0 at rows
/// 1 to 5 and pane 1 at rows 6 to 10, each with its title on its first row.
fn drawn(app: &mut App) {
    app.screen = Screen::Observer;
    app.observer.reset_scope("/work", "parent");
    app.observer.rows(vec![running("a"), running("b")]);
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    terminal
        .draw(|frame| app.observer.draw(frame, frame.area(), true))
        .unwrap();
    assert_eq!(
        app.observer.geometry,
        [(0, Rect::new(0, 1, 60, 5)), (1, Rect::new(0, 6, 60, 5))]
    );
}

async fn select(app: &mut App, backend: &Backend<'_>, phase: DragPhase, col: u16, row: u16) {
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let event = TuiEvent::Select { phase, col, row };
    let action = apply_input(
        app,
        &mut terminal,
        event,
        &CancellationToken::new(),
        backend,
    )
    .await
    .unwrap();
    assert_eq!(action, None);
}

#[tokio::test]
async fn a_press_inside_a_pane_focuses_it_without_toggling() {
    let remote = Remote::offline(Vec::new());
    let backend = Backend::Attach(&remote);
    let mut app = App::new(&backend);
    drawn(&mut app);

    select(&mut app, &backend, DragPhase::Start, 4, 8).await;
    assert_eq!(app.observer.focused, 1);
    assert!(!app.observer.is_collapsed(0));
    assert!(!app.observer.is_collapsed(1));
}

#[tokio::test]
async fn a_press_on_a_pane_title_toggles_that_pane() {
    let remote = Remote::offline(Vec::new());
    let backend = Backend::Attach(&remote);
    let mut app = App::new(&backend);
    drawn(&mut app);

    select(&mut app, &backend, DragPhase::Start, 4, 6).await;
    assert_eq!(app.observer.focused, 1);
    assert!(app.observer.is_collapsed(1), "the title press collapses");
    assert!(!app.observer.is_collapsed(0));
}

#[tokio::test]
async fn a_drag_or_release_over_a_pane_neither_toggles_nor_focuses() {
    let remote = Remote::offline(Vec::new());
    let backend = Backend::Attach(&remote);
    let mut app = App::new(&backend);
    drawn(&mut app);

    for (phase, row) in [
        (DragPhase::Extend, 6),
        (DragPhase::End, 6),
        (DragPhase::Extend, 8),
        (DragPhase::End, 8),
    ] {
        select(&mut app, &backend, phase, 4, row).await;
        assert_eq!(app.observer.focused, 0, "{phase:?} at row {row}");
        assert!(!app.observer.is_collapsed(1), "{phase:?} at row {row}");
    }
}
