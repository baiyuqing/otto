use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn node(id: &str, needs: &[&str], status: &str) -> Node {
    Node {
        id: id.into(),
        needs: needs.iter().map(|s| (*s).into()).collect(),
        agent: "worker".into(),
        status: status.into(),
        attempt: 1,
        error: "".into(),
        elapsed_secs: Some(7),
    }
}

fn run(id: &str) -> RunSummary {
    RunSummary {
        id: id.into(),
        workflow: "pipeline".into(),
        status: "running".into(),
    }
}

fn snapshot(steps: Vec<Node>) -> Snapshot {
    Snapshot {
        runs: vec![run("a"), run("b")],
        selected: Some(RunDetail {
            summary: run("a"),
            steps,
        }),
    }
}

fn draw(page: &Page, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| page.render(frame, frame.area()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn navigation_reaches_all_roots_and_diamond_branches() {
    let mut page = Page::default();
    page.apply(snapshot(vec![
        node("root-a", &[], "succeeded"),
        node("root-b", &[], "succeeded"),
        node("left", &["root-a"], "pending"),
        node("right", &["root-a", "root-b"], "pending"),
        node("join", &["left", "right"], "pending"),
    ]));
    assert_eq!(page.node.as_deref(), Some("root-a"));
    page.key(KeyCode::Down);
    assert_eq!(page.node.as_deref(), Some("root-b"));
    page.key(KeyCode::Right);
    assert_eq!(page.node.as_deref(), Some("right"));
    page.key(KeyCode::Up);
    assert_eq!(page.node.as_deref(), Some("left"));
    page.key(KeyCode::Right);
    assert_eq!(page.node.as_deref(), Some("join"));
    page.key(KeyCode::Left);
    assert_eq!(page.node.as_deref(), Some("left"));
    page.key(KeyCode::Down);
    assert_eq!(page.node.as_deref(), Some("right"));
    page.key(KeyCode::Left);
    assert_eq!(page.node.as_deref(), Some("root-b"));
}

#[test]
fn skipped_levels_are_drawn_and_navigation_uses_actual_edges() {
    let mut page = Page::default();
    page.apply(snapshot(vec![
        node("a", &[], "succeeded"),
        node("b", &["a"], "succeeded"),
        node("c", &["b", "a"], "pending"),
    ]));
    let graph = Graph::new(&page.detail.as_ref().unwrap().steps);
    assert_eq!(graph.levels, vec![0, 1, 2]);
    assert_eq!(graph.parents[2], vec![1, 0]);
    let output = draw(&page, 100, 14);
    assert!(output.contains('─'), "edge missing: {output}");
    assert!(output.contains("c"), "destination missing: {output}");
    page.node = Some("c".into());
    page.key(KeyCode::Left);
    assert_eq!(page.node.as_deref(), Some("b"));
    page.node = Some("a".into());
    page.key(KeyCode::Right);
    assert_eq!(page.node.as_deref(), Some("b"));
}

#[test]
fn statuses_are_authoritative_even_when_all_needs_succeeded() {
    let mut page = Page::default();
    page.apply(snapshot(vec![
        node("done", &[], "succeeded"),
        node("ready", &["done"], "pending"),
    ]));
    assert_eq!(status_glyph("pending"), "○");
    assert_eq!(status_glyph("waiting"), "◇");
    assert_eq!(status_glyph("ready"), "◌");
    assert_eq!(status_glyph("interrupted"), "!");
    assert_eq!(status_glyph("mystery"), "?");
    assert_ne!(status_glyph("pending"), status_glyph("running"));
    let text = draw(&page, 84, 12);
    assert!(
        text.contains("○ ready"),
        "ready node must not be displayed as running: {text}"
    );
    page.key(KeyCode::Right);
    page.key(KeyCode::Enter);
    let details = draw(&page, 84, 12);
    assert!(details.contains("Status: pending"));
    assert!(details.contains("Needs: done"));
    assert!(details.contains("Duration: 7s"));
}

#[test]
fn picker_loading_error_and_poll_preserve_selection() {
    let mut page = Page::default();
    assert!(draw(&page, 40, 7).contains("Loading"));
    page.apply(snapshot(vec![
        node("root", &[], "running"),
        node("child", &["root"], "pending"),
    ]));
    page.key(KeyCode::Right);
    page.set_error("unavailable".into());
    assert!(draw(&page, 60, 9).contains("child"));
    assert!(draw(&page, 60, 9).contains("unavailable"));
    page.apply(snapshot(vec![
        node("root", &[], "succeeded"),
        node("child", &["root"], "running"),
    ]));
    assert_eq!(page.node.as_deref(), Some("child"));
    assert_eq!(page.key(KeyCode::Char('r')), Action::None);
    page.key(KeyCode::Down);
    assert_eq!(page.key(KeyCode::Enter), Action::Refresh);
    assert_eq!(page.selected_run().as_deref(), Some("b"));
    assert!(draw(&page, 50, 8).contains("Loading"));
    page.apply(snapshot(vec![node("root", &[], "succeeded")])); // late response for old run
    assert!(page.detail.is_none());
    page.set_error("offline".into());
    assert!(draw(&page, 50, 8).contains("offline"));
    page.key(KeyCode::Char('r'));
    assert_eq!(page.key(KeyCode::Esc), Action::None);
    assert_eq!(page.key(KeyCode::Esc), Action::Close);
}

#[test]
fn bounded_and_control_safe_on_small_screens() {
    let mut page = Page::default();
    let steps = (0..600)
        .map(|i| node(&format!("\u{1b}[31mnode-{i}"), &[], "unknown"))
        .collect();
    page.apply(snapshot(steps));
    assert_eq!(page.detail.as_ref().unwrap().steps.len(), MAX_NODES);
    assert_eq!(page.omitted_nodes, 88);
    for (w, h) in [(1, 1), (5, 3), (16, 5), (60, 8)] {
        let text = draw(&page, w, h);
        assert!(!text.contains('\u{1b}'));
    }
    page.apply(Snapshot {
        runs: vec![],
        selected: None,
    });
    assert!(draw(&page, 50, 8).contains("No runs"));
    assert_eq!(page.selected_run(), None);
    let many: Vec<_> = (0..1_000).map(|_| "one").collect();
    assert!(bounded_list(many.iter().copied(), 250).chars().count() < 260);
}
