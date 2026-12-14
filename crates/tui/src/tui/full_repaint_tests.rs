//! A turn end makes the next redraw overwrite terminal cells that ratatui believes are unchanged.

use super::*;
use ratatui::backend::{Backend as _, TestBackend};
use ratatui::buffer::Cell;
use ratatui::style::Color;

#[tokio::test]
async fn turn_end_redraw_overwrites_stale_terminal_cells() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        Arc::new(otto_controller::fixtures::controller(workspace.path(), sessions.path()).await);
    let backend = app::Backend::Local(&controller);
    let mut app = App::new(&backend);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    redraw(&mut terminal, &mut app).unwrap();

    let (x, y) = {
        let buffer = terminal.backend().buffer();
        let area = buffer.area;
        (0..area.height)
            .flat_map(|y| (0..area.width).map(move |x| (x, y)))
            .find(|&(x, y)| buffer[(x, y)].symbol() == " ")
            .expect("a blank cell")
    };
    let mut stale = Cell::default();
    stale.set_symbol(" ").set_bg(Color::DarkGray);
    terminal
        .backend_mut()
        .draw(std::iter::once((x, y, &stale)))
        .unwrap();
    assert_eq!(terminal.backend().buffer()[(x, y)].bg, Color::DarkGray);

    redraw(&mut terminal, &mut app).unwrap();
    assert_eq!(
        terminal.backend().buffer()[(x, y)].bg,
        Color::DarkGray,
        "a normal frame does not repaint unchanged cells"
    );

    app.end_turn();
    redraw(&mut terminal, &mut app).unwrap();
    assert_eq!(terminal.backend().buffer()[(x, y)].bg, Color::Reset);
    assert!(!app.full_repaint);
}
