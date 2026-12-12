//! Tests for prompts, replies and tool calls drawn in the transcript.

use super::*;

/// The drawn frame, not the row builder: a prompt, the reply after it,
/// and a tool call each reach the screen under their own marker, so a
/// turn boundary is visible in the rendering the reader actually sees.
/// `transcript`'s own tests cover the row rules.
#[tokio::test]
async fn a_drawn_turn_shows_a_prompt_a_reply_and_a_tool_call_apart() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.entries = vec![
        Entry {
            kind: Some(EntryKind::User),
            raw: "hello otto".to_string(),
            ..Default::default()
        },
        Entry {
            kind: Some(EntryKind::Tool),
            tool_call_id: "call-1".to_string(),
            tool_name: "bash".to_string(),
            tool_args: r#"{"command":"ls"}"#.to_string(),
            tool_output: "a.txt".to_string(),
            tool_done: true,
            ..Default::default()
        },
        Entry {
            kind: Some(EntryKind::Assistant),
            raw: "the reply".to_string(),
            ..Default::default()
        },
    ];

    let screen = rendered(&mut app, 60, 12);

    assert!(screen.contains("❯ hello otto"), "{screen}");
    assert!(screen.contains("\u{23fa} bash(ls)"), "{screen}");
    assert!(screen.contains("\u{23bf} completed"), "{screen}");
    assert!(screen.contains("a.txt"), "{screen}");
    assert!(
        !screen.contains("{\"command\""),
        "raw arguments must stay folded: {screen}"
    );
    assert!(screen.contains("\u{23fa} the reply"), "{screen}");
}

/// A prompt too wide for the terminal keeps one marker and an aligned
/// indent on the rows the wrap produced, which is what `Paragraph::wrap`
/// used to lose entirely.
#[tokio::test]
async fn a_wrapped_prompt_is_marked_once_and_stays_aligned() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.entries = vec![Entry {
        kind: Some(EntryKind::User),
        raw: "alpha bravo charlie delta echo foxtrot golf".to_string(),
        ..Default::default()
    }];

    let rows = screen_rows(&mut app, 44, 10);
    let prompt: Vec<&String> = rows.iter().filter(|row| !row.is_empty()).take(2).collect();

    assert_eq!(prompt.len(), 2, "{rows:?}");
    assert!(prompt[0].starts_with("❯ "), "{rows:?}");
    assert!(prompt[1].starts_with("  "), "{rows:?}");
    assert!(!prompt[1].trim_start().starts_with('\u{276f}'), "{rows:?}");
}

/// User prompts retain their marker without introducing a background band.
#[tokio::test]
async fn a_drawn_prompt_uses_the_default_background() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.entries = vec![Entry {
        kind: Some(EntryKind::User),
        raw: "hi".to_string(),
        ..Default::default()
    }];
    let (width, height) = (40u16, 10u16);
    let buffer = drawn(&mut app, width, height);
    let row = prompt_row(&buffer, width, height).expect("the prompt row is on screen");
    for x in SIDE_MARGIN..width - SIDE_MARGIN {
        let cell = buffer.cell((x, row)).expect("cell in bounds");
        assert_eq!(
            cell.bg,
            ratatui::style::Color::Reset,
            "column {x} is banded"
        );
    }
}

/// Even with wide glyphs the prompt has no coloured background, and the
/// composer below it also uses the default background for text and padding.
#[tokio::test]
async fn wide_prompt_and_composer_use_default_background() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.entries = vec![Entry {
        kind: Some(EntryKind::User),
        raw: "集群数量极多".to_string(),
        ..Default::default()
    }];
    app.input = "draft".chars().collect();
    let (width, height) = (44u16, 12u16);
    let buffer = drawn(&mut app, width, height);
    let row = prompt_row(&buffer, width, height).expect("the prompt row is on screen");
    let mut text = String::new();
    let mut x = SIDE_MARGIN;
    while x < width - SIDE_MARGIN {
        let cell = buffer.cell((x, row)).expect("cell in bounds");
        assert_eq!(
            cell.bg,
            ratatui::style::Color::Reset,
            "column {x} is banded"
        );
        text.push_str(cell.symbol());
        x += cell.symbol().width().max(1) as u16;
    }
    assert_eq!(text.trim_end(), "❯ 集群数量极多");
    let composer = (row + 1..height)
        .find(|&y| {
            (SIDE_MARGIN + 2..width - SIDE_MARGIN)
                .any(|x| buffer.cell((x, y)).is_some_and(|cell| cell.symbol() == "d"))
        })
        .expect("draft is visible");
    for x in SIDE_MARGIN..width - SIDE_MARGIN {
        let cell = buffer.cell((x, composer)).expect("cell in bounds");
        assert_eq!(
            cell.bg,
            ratatui::style::Color::Reset,
            "composer column {x} is banded"
        );
    }
}
