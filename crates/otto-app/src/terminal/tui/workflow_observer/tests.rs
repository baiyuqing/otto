use super::graph::Graph;
use super::text::{Clock, clean_char, fit, format_duration, text_lines};
use super::*;
use chrono::{FixedOffset, TimeZone, Utc};
use otto_runtime::workflow::observer::{Node, RunDetail, RunList, RunSummary};
mod activity;
mod step;
mod timeline;

use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

fn clock() -> Clock {
    Clock {
        offset: FixedOffset::east_opt(0).unwrap(),
        now: Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap(),
    }
}

fn node(id: &str, needs: &[&str], status: &str) -> Node {
    Node {
        id: id.into(),
        kind: "agent".into(),
        needs: needs.iter().map(|s| (*s).into()).collect(),
        agent: "worker".into(),
        status: status.into(),
        attempt: 1,
        error: "".into(),
        started_at: Some("2026-11-30T11:59:00Z".into()),
        finished_at: None,
        elapsed_secs: Some(7),
        reused: false,
    }
}

fn run(id: &str, status: &str) -> RunSummary {
    RunSummary {
        id: id.into(),
        workflow: "pipeline".into(),
        status: status.into(),
        created_at: "2026-11-30T11:00:00Z".into(),
        elapsed_secs: 3_720,
    }
}

fn list(runs: Vec<RunSummary>) -> RunList {
    RunList {
        runs,
        running: 0,
        waiting: 0,
        truncated: false,
    }
}

fn detail(id: &str, steps: Vec<Node>) -> RunDetail {
    RunDetail {
        summary: run(id, "running"),
        model: "model-x".into(),
        forked_from_run_id: None,
        input: "do the thing".into(),
        input_truncated: false,
        steps,
    }
}

fn page_with(steps: Vec<Node>) -> Page {
    let mut page = Page::default();
    page.apply_runs(list(vec![run("a", "running"), run("b", "succeeded")]));
    page.apply_detail("a", Some(detail("a", steps)));
    page
}

fn render_buffer(page: &mut Page, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| page.render_at(frame, frame.area(), &clock()))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn draw(page: &mut Page, width: u16, height: u16) -> String {
    let buffer = render_buffer(page, width, height);
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Position of the first occurrence of `needle` within one row.
fn locate(page: &mut Page, width: u16, height: u16, needle: &str) -> Option<(u16, u16)> {
    let text = draw(page, width, height);
    text.lines().enumerate().find_map(|(y, row)| {
        row.find(needle)
            .map(|byte| (row[..byte].chars().count() as u16, y as u16))
    })
}

#[test]
fn navigation_reaches_all_roots_and_diamond_branches() {
    let mut page = page_with(vec![
        node("root-a", &[], "succeeded"),
        node("root-b", &[], "succeeded"),
        node("left", &["root-a"], "pending"),
        node("right", &["root-a", "root-b"], "pending"),
        node("join", &["left", "right"], "pending"),
    ]);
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
    let mut page = page_with(vec![
        node("a", &[], "succeeded"),
        node("b", &["a"], "succeeded"),
        node("c", &["b", "a"], "pending"),
    ]);
    let graph = Graph::new(&page.detail.as_ref().unwrap().steps);
    assert_eq!(graph.levels, vec![0, 1, 2]);
    assert_eq!(graph.parents[2], vec![1, 0]);
    let output = draw(&mut page, 100, 14);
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
fn cycles_are_laid_out_without_looping() {
    let mut page = page_with(vec![
        node("x", &["y"], "pending"),
        node("y", &["x"], "pending"),
    ]);
    let graph = Graph::new(&page.detail.as_ref().unwrap().steps);
    assert_eq!(graph.levels, vec![0, 0]);
    assert!(draw(&mut page, 80, 12).contains("x"));
}

#[test]
fn statuses_are_authoritative_even_when_all_needs_succeeded() {
    let mut page = page_with(vec![
        node("done", &[], "succeeded"),
        node("ready", &["done"], "pending"),
    ]);
    let text = draw(&mut page, 84, 12);
    assert!(
        text.contains("○ ready"),
        "ready node must not be displayed as running: {text}"
    );
    page.key(KeyCode::Right);
    page.key(KeyCode::Enter);
    assert_eq!(page.view, View::Details);
    let details = draw(&mut page, 84, 12);
    assert!(details.contains("○ ready  pending"), "{details}");
    assert!(details.contains("needs  ✓ done"), "{details}");
    assert!(details.contains("7s"), "{details}");
}

#[test]
fn picker_loading_error_and_poll_preserve_selection() {
    let mut page = Page::default();
    assert!(draw(&mut page, 40, 7).contains("Loading"));
    page = page_with(vec![
        node("root", &[], "running"),
        node("child", &["root"], "pending"),
    ]);
    page.key(KeyCode::Right);
    page.set_error("unavailable".into());
    assert!(draw(&mut page, 60, 9).contains("child"));
    assert!(draw(&mut page, 60, 9).contains("unavailable"));
    page.apply_detail(
        "a",
        Some(detail(
            "a",
            vec![
                node("root", &[], "succeeded"),
                node("child", &["root"], "running"),
            ],
        )),
    );
    assert_eq!(page.node.as_deref(), Some("child"));
    assert_eq!(page.key(KeyCode::Char('r')), Action::None);
    assert_eq!(page.view, View::Picker);
    assert!(draw(&mut page, 80, 8).contains("› ▶ pipeline"));
    page.key(KeyCode::Down);
    assert_eq!(page.key(KeyCode::Enter), Action::Refresh);
    assert_eq!(page.selected_run().as_deref(), Some("b"));
    assert!(draw(&mut page, 50, 8).contains("Loading"));
    // A late response for the previous run is ignored.
    page.apply_detail("a", Some(detail("a", vec![node("root", &[], "succeeded")])));
    assert!(page.detail.is_none());
    page.set_error("offline".into());
    assert!(draw(&mut page, 50, 8).contains("offline"));
    page.key(KeyCode::Char('r'));
    assert_eq!(page.key(KeyCode::Esc), Action::None);
    assert_eq!(page.key(KeyCode::Esc), Action::Close);
}

#[test]
fn bounded_and_control_safe_on_small_screens() {
    let steps = (0..600)
        .map(|i| node(&format!("\u{1b}[31mnode-{i}"), &[], "unknown"))
        .collect();
    let mut page = page_with(steps);
    assert_eq!(page.detail.as_ref().unwrap().steps.len(), MAX_NODES);
    assert_eq!(page.omitted_nodes, 88);
    for (w, h) in [(1, 1), (5, 3), (16, 5), (60, 8), (130, 10), (120, 3)] {
        let text = draw(&mut page, w, h);
        assert!(!text.contains('\u{1b}'));
    }
    page.key(KeyCode::Enter);
    page.key(KeyCode::Char('i'));
    for (w, h) in [(1, 1), (5, 3), (60, 8)] {
        assert!(!draw(&mut page, w, h).contains('\u{1b}'));
    }
    page.apply_runs(list(vec![]));
    assert!(draw(&mut page, 50, 8).contains("No runs"));
    assert_eq!(page.selected_run(), None);
}

#[test]
fn wide_terminal_shows_detail_pane_and_narrow_does_not() {
    let mut steps = vec![node("a", &[], "succeeded"), node("bad", &["a"], "failed")];
    steps[1].error = "boom happened".into();
    let mut page = page_with(steps);
    let wide = draw(&mut page, 140, 24);
    assert!(wide.contains("boom happened"), "{wide}");
    assert!(wide.contains('│'));
    assert!(wide.contains("needs  ✓ a"), "{wide}");
    // The pane follows the selection.
    page.key(KeyCode::Left);
    let moved = draw(&mut page, 140, 24);
    assert!(!moved.contains("boom happened"), "{moved}");
    assert!(moved.contains("blocks ✕ bad"), "{moved}");
    page.key(KeyCode::Right);
    let narrow = draw(&mut page, 80, 24);
    assert!(!narrow.contains("boom happened"), "{narrow}");
    page.key(KeyCode::Enter);
    assert!(draw(&mut page, 80, 24).contains("boom happened"));
    assert_eq!(page.key(KeyCode::Esc), Action::None);
    assert_eq!(page.view, View::Graph);
}

#[test]
fn initial_selection_prefers_failed_and_later_details_keep_user_selection() {
    let steps = vec![
        node("a", &[], "succeeded"),
        node("run", &["a"], "running"),
        node("bad", &["a"], "failed"),
    ];
    let mut page = page_with(steps.clone());
    assert_eq!(page.node.as_deref(), Some("bad"));
    page.key(KeyCode::Left);
    assert_eq!(page.node.as_deref(), Some("a"));
    page.apply_detail("a", Some(detail("a", steps)));
    assert_eq!(page.node.as_deref(), Some("a"));
    // The selected step disappears: selection is chosen again.
    page.apply_detail("a", Some(detail("a", vec![node("run", &[], "running")])));
    assert_eq!(page.node.as_deref(), Some("run"));

    let page = page_with(vec![
        node("a", &[], "succeeded"),
        node("w", &[], "waiting"),
        node("r", &[], "running"),
    ]);
    assert_eq!(page.node.as_deref(), Some("w"));
    let page = page_with(vec![node("a", &[], "succeeded"), node("r", &[], "running")]);
    assert_eq!(page.node.as_deref(), Some("r"));
    let page = page_with(vec![node("a", &[], "succeeded"), node("b", &[], "pending")]);
    assert_eq!(page.node.as_deref(), Some("a"));
}

#[test]
fn initial_run_prefers_waiting_then_running() {
    let mut page = Page::default();
    page.apply_runs(list(vec![
        run("n", "succeeded"),
        run("r", "running"),
        run("w", "waiting"),
    ]));
    assert_eq!(page.selected_run().as_deref(), Some("w"));
    let mut page = Page::default();
    page.apply_runs(list(vec![run("n", "succeeded"), run("r", "running")]));
    assert_eq!(page.selected_run().as_deref(), Some("r"));
    let mut page = Page::default();
    page.apply_runs(list(vec![run("n", "succeeded"), run("m", "failed")]));
    assert_eq!(page.selected_run().as_deref(), Some("n"));
    // A later list never replaces the selection.
    page.apply_runs(list(vec![run("w", "waiting"), run("n", "succeeded")]));
    assert_eq!(page.selected_run().as_deref(), Some("n"));
}

#[test]
fn selected_node_is_reversed_and_failed_label_is_red() {
    let mut page = page_with(vec![
        node("a", &[], "succeeded"),
        node("bad", &["a"], "failed"),
    ]);
    let (x, y) = locate(&mut page, 80, 20, "✕ bad").unwrap();
    let buffer = render_buffer(&mut page, 80, 20);
    let cell = &buffer[(x, y)];
    assert!(cell.modifier.contains(Modifier::REVERSED));
    assert_eq!(cell.fg, Color::Red);
    page.key(KeyCode::Left);
    // The graph scrolls with the selection, so locate the label again.
    let (x, y) = locate(&mut page, 80, 20, "✕ bad").unwrap();
    let buffer = render_buffer(&mut page, 80, 20);
    let cell = &buffer[(x, y)];
    assert!(!cell.modifier.contains(Modifier::REVERSED));
    assert_eq!(cell.fg, Color::Red);
    let (ax, ay) = locate(&mut page, 80, 20, "✓ a").unwrap();
    let cell = &buffer[(ax, ay)];
    assert!(cell.modifier.contains(Modifier::REVERSED));
    assert_eq!(cell.fg, Color::Green);
}

#[test]
fn multi_line_error_is_scrollable_and_control_safe() {
    let error = (0..60)
        .map(|i| format!("err-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut steps = vec![node("a", &[], "succeeded"), node("bad", &["a"], "failed")];
    steps[1].error = error;
    let mut page = page_with(steps);
    let first = draw(&mut page, 140, 20);
    assert!(first.contains("err-00"), "{first}");
    assert!(first.contains("err-01"));
    let row_of = |text: &str, needle: &str| text.lines().position(|l| l.contains(needle));
    assert_ne!(row_of(&first, "err-00"), row_of(&first, "err-01"));
    assert!(!first.contains("err-40"));
    page.key(KeyCode::PageDown);
    assert!(page.scroll > 0);
    let scrolled = draw(&mut page, 140, 20);
    assert!(!scrolled.contains("err-00"), "{scrolled}");
    assert!(scrolled.contains("err-20"), "{scrolled}");
    page.key(KeyCode::PageUp);
    assert_eq!(page.scroll, 0);
    page.key(KeyCode::PageDown);
    page.key(KeyCode::PageDown);
    page.key(KeyCode::Left);
    assert_eq!(page.scroll, 0, "moving to another step resets the scroll");
    page.key(KeyCode::Right);
    assert!(draw(&mut page, 140, 20).contains("err-00"));

    let mut steps = vec![node("bad", &[], "failed")];
    steps[0].error = "line one\nline two\u{1b}[31m\r\nline three".into();
    let mut page = page_with(steps);
    let text = draw(&mut page, 140, 20);
    assert!(!text.contains('\u{1b}') && !text.contains('\r'));
    let one = text.lines().position(|l| l.contains("line one")).unwrap();
    let two = text.lines().position(|l| l.contains("line two")).unwrap();
    let three = text.lines().position(|l| l.contains("line three")).unwrap();
    assert!(one < two && two < three);
}

#[test]
fn header_shows_counts_times_model_and_fork() {
    let mut steps: Vec<Node> = (0..5)
        .map(|i| node(&format!("s{i}"), &[], "succeeded"))
        .collect();
    steps.push(node("r", &[], "running"));
    steps.push(node("f", &[], "failed"));
    let mut page = Page::default();
    page.apply_runs(list(vec![run("a", "running")]));
    let mut d = detail("a", steps);
    d.forked_from_run_id = Some("abcdefghijklmnop".into());
    page.apply_detail("a", Some(d));
    let text = draw(&mut page, 200, 20);
    let first = text.lines().next().unwrap();
    assert!(
        first.contains(
            "pipeline · a · running · started 11:00:00 · 1h02m · model-x · forked from abcdefghijkl"
        ),
        "{first}"
    );
    assert!(!first.contains("abcdefghijklm"));
    assert!(
        text.lines().nth(1).unwrap().contains("7 steps ✓5 ▶1 ✕1"),
        "{text}"
    );
}

#[test]
fn node_caption_for_approval_reuse_and_attempts() {
    let mut approval = node("gate", &[], "waiting");
    approval.kind = "approval".into();
    approval.elapsed_secs = Some(180);
    let mut page = page_with(vec![approval.clone()]);
    assert!(draw(&mut page, 80, 12).contains("approval waiting 3m00s"));
    approval.status = "succeeded".into();
    assert_eq!(graph::node_caption(&approval), "approval · 3m00s");
    approval.elapsed_secs = None;
    assert_eq!(graph::node_caption(&approval), "approval");

    let mut retried = node("t", &[], "running");
    retried.attempt = 3;
    retried.reused = true;
    retried.agent = "a-very-long-agent-name-here".into();
    let caption = graph::node_caption(&retried);
    assert!(caption.ends_with("7s ×3 reused"), "{caption}");
    assert!(caption.contains('…'));
    assert!(caption.chars().count() <= 23);
    assert_eq!(graph::node_caption(&node("p", &[], "pending")), "worker 7s");
}

#[test]
fn run_info_shows_input_and_truncation_note() {
    let mut page = Page::default();
    page.apply_runs(list(vec![run("a", "running")]));
    let mut d = detail("a", vec![node("a1", &[], "running")]);
    d.input = "first line\nsecond\u{1b}[0m line".into();
    d.input_truncated = true;
    page.apply_detail("a", Some(d));
    assert_eq!(page.key(KeyCode::Char('i')), Action::None);
    assert_eq!(page.view, View::RunInfo);
    let text = draw(&mut page, 80, 20);
    assert!(text.contains("Input"), "{text}");
    assert!(text.contains("first line"));
    assert!(text.contains("second"));
    assert!(!text.contains('\u{1b}'));
    assert!(text.contains("… (first 512 characters)"));
    assert!(text.contains("2026-11-30 11:00:00"));
    assert!(text.contains("model-x"));
    assert_eq!(page.key(KeyCode::Esc), Action::None);
    assert_eq!(page.view, View::Graph);
    assert_eq!(page.key(KeyCode::Esc), Action::Close);
}

#[test]
fn detail_for_another_run_is_ignored_and_none_means_not_found() {
    let mut page = page_with(vec![node("a1", &[], "running")]);
    page.apply_detail("b", Some(detail("b", vec![node("other", &[], "running")])));
    assert_eq!(page.node.as_deref(), Some("a1"));
    page.apply_detail("b", None);
    assert!(page.detail.is_some());
    page.apply_detail("a", None);
    assert!(page.detail.is_none());
    assert!(draw(&mut page, 60, 10).contains("Run not found"));
    // The run list is kept.
    page.key(KeyCode::Char('r'));
    assert!(draw(&mut page, 60, 10).contains("pipeline"));
    // A later list does not hide the notice.
    page.key(KeyCode::Esc);
    page.apply_runs(list(vec![run("a", "running")]));
    assert!(draw(&mut page, 60, 10).contains("Run not found"));
}

#[test]
fn truncated_run_list_shows_a_notice() {
    let mut page = Page::default();
    let mut runs = list(vec![run("a", "running")]);
    runs.truncated = true;
    page.apply_runs(runs);
    assert!(draw(&mut page, 60, 10).contains("Older runs not shown"));
}

#[test]
fn durations_use_seconds_minutes_and_hours() {
    assert_eq!(format_duration(0), "0s");
    assert_eq!(format_duration(12), "12s");
    assert_eq!(format_duration(59), "59s");
    assert_eq!(format_duration(60), "1m00s");
    assert_eq!(format_duration(290), "4m50s");
    assert_eq!(format_duration(3_599), "59m59s");
    assert_eq!(format_duration(3_720), "1h02m");
}

#[test]
fn clock_uses_the_given_offset_and_date() {
    let offset = FixedOffset::east_opt(8 * 3_600).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 16, 0, 0).unwrap(); // 2026-12-01 00:00 at +08:00
    let clock = Clock { offset, now };
    assert_eq!(
        clock.short("2026-11-30T23:30:00Z").as_deref(),
        Some("07:30:00")
    );
    assert_eq!(
        clock.short("2026-11-30T01:00:00+00:00").as_deref(),
        Some("11-30 09:00")
    );
    assert_eq!(
        clock.full("2026-11-30T23:30:05Z").as_deref(),
        Some("2026-12-01 07:30:05")
    );
    assert_eq!(clock.short("not a time"), None);
    assert_eq!(clock.short(""), None);
}

#[test]
fn sanitizing_removes_controls_and_bounds_fields() {
    assert_eq!(clean_char('\u{1b}'), ' ');
    assert_eq!(clean_char('\r'), ' ');
    assert_eq!(clean_char('\t'), ' ');
    assert_eq!(clean_char('\u{202e}'), ' ');
    assert_eq!(fit("abcdef", 4), "abc…");
    assert_eq!(fit("abc", 4), "abc");
    assert_eq!(fit("日本語", 5), "日本…");
    assert_eq!(fit("abc", 0), "");
    let lines = text_lines("a\r\nb\u{1b}[0m\n\nc", 10);
    assert_eq!(lines, vec!["a", "b [0m", "", "c"]);
    let long = "x".repeat(10_000);
    assert_eq!(text_lines(&long, 10)[0].chars().count(), 4_096);
    let many = "l\n".repeat(1_000);
    assert_eq!(text_lines(&many, 400).len(), 400);
}
