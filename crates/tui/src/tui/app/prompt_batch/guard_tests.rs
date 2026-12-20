//! Which Enter submissions enter the one-second undo window, the entry a
//! buffered prompt shows, and the checks before the buffered prompt starts
//! its model turn.

use super::*;

async fn local() -> (tempfile::TempDir, Controller, App) {
    let root = tempfile::tempdir().unwrap();
    let controller =
        otto_controller::fixtures::controller(root.path(), &root.path().join("sessions")).await;
    let app = App::new(&Backend::Local(&controller));
    (root, controller, app)
}

#[tokio::test]
async fn slash_commands_blank_text_and_text_during_a_turn_are_not_buffered() {
    let (_root, controller, mut app) = local().await;
    let now = Instant::now();
    assert!(!app.buffer_prompt("/help", &controller, now));
    assert!(!app.buffer_prompt(" \t ", &controller, now));
    app.start_turn();
    assert!(!app.buffer_prompt("有文字", &controller, now));
    assert!(!app.has_prompt_batch());
    assert!(app.entries.is_empty());
    assert!(controller.input_submissions().unwrap().is_empty());
}

#[tokio::test]
async fn a_changed_session_id_keeps_the_draft_and_saves_nothing() {
    let (_root, controller, mut app) = local().await;
    app.info.session_id = "another-session".into();
    app.composer.set_input("保留草稿");
    assert!(app.buffer_prompt("保留草稿", &controller, Instant::now()));
    assert!(!app.has_prompt_batch());
    assert_eq!(
        app.composer_notice_lines(),
        ["Session changed; input was not submitted. Draft retained."]
    );
    assert_eq!(app.composer.input.iter().collect::<String>(), "保留草稿");
    assert!(app.entries.is_empty());
    assert!(controller.input_submissions().unwrap().is_empty());
}

#[tokio::test]
async fn a_buffered_prompt_is_one_transcript_entry_keyed_by_its_input_id() {
    let (_root, controller, mut app) = local().await;
    assert!(app.buffer_prompt("第一行", &controller, Instant::now()));
    assert!(app.has_prompt_batch());
    let id = controller.history().last().unwrap().input_id.clone();
    assert_eq!(app.entries.len(), 1);
    let entry = &app.entries[0];
    assert_eq!(entry.id, format!("input-{id}"));
    assert_eq!(entry.input_id, id);
    assert_eq!(entry.kind, Some(EntryKind::User));
    assert_eq!(entry.raw, "第一行");
    assert_eq!(
        entry.input_label,
        format!("[{id}] Submitted · waiting for model")
    );
    // The delivery of the same input finds this entry by its id.
    app.append_delivered_input(&id, "第一行".into(), format!("[{id}] delivered"));
    assert_eq!(app.entries.len(), 1);
}

#[tokio::test]
async fn the_deadline_is_withheld_while_a_turn_runs() {
    let (_root, controller, mut app) = local().await;
    let now = Instant::now();
    assert!(app.buffer_prompt("等待", &controller, now));
    let due = now + Duration::from_secs(1);
    assert_eq!(app.prompt_batch_deadline(&controller), Some(due));

    app.start_turn();
    assert_eq!(app.prompt_batch_deadline(&controller), None);
    assert_eq!(app.flush_prompt_batch(&controller, due), None);
    assert!(app.has_prompt_batch());

    app.end_turn();
    let id = controller.history().last().unwrap().input_id.clone();
    assert_eq!(
        app.flush_prompt_batch(&controller, due),
        Some(Action::LocalPrompt {
            text: "等待".into(),
            input_id: id,
            delivery: InputDelivery::Direct,
        })
    );
}

#[tokio::test]
async fn a_session_change_before_the_deadline_returns_the_prompt_to_the_composer() {
    let (_root, controller, mut app) = local().await;
    let now = Instant::now();
    assert!(app.buffer_prompt("回到编辑器", &controller, now));
    app.info.session_id = "another-session".into();
    assert_eq!(
        app.flush_prompt_batch(&controller, now + Duration::from_secs(1)),
        None
    );
    assert!(!app.has_prompt_batch());
    assert_eq!(app.composer.input.iter().collect::<String>(), "回到编辑器");
    assert!(app.entries.is_empty());
    assert_eq!(
        controller.input_submissions().unwrap()[0].state,
        "withdrawn"
    );
}
