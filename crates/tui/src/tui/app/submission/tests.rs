//! Enter and queued-input submission paths, the transcript entry of a direct
//! local record, and `/skill` completions.

use super::*;
use otto_core::model::InputDelivery;

fn attached() -> (App, Remote) {
    let remote = Remote::offline(Vec::new());
    let app = App::new(&Backend::Attach(&remote));
    (app, remote)
}

async fn local() -> (tempfile::TempDir, tempfile::TempDir, Controller, App) {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = otto_controller::fixtures::controller(workspace.path(), sessions.path()).await;
    let app = App::new(&Backend::Local(&controller));
    (workspace, sessions, controller, app)
}

fn submit(app: &mut App, backend: &Backend<'_>, text: &str) -> Option<Action> {
    app.composer.set_input(text);
    app.submit_input(backend, &CancellationToken::new())
}

fn draft(app: &App) -> String {
    app.composer.input.iter().collect()
}

fn queued(app: &App) -> Vec<QueuedItem> {
    app.queued_input.items().cloned().collect()
}

#[test]
fn an_unattached_idle_prompt_is_echoed_as_a_numbered_user_entry() {
    let (mut app, remote) = attached();
    app.attached = false;
    app.push_system("earlier notice");
    assert_eq!(
        submit(&mut app, &Backend::Attach(&remote), "你好"),
        Some(Action::Prompt("你好".into()))
    );
    assert!(queued(&app).is_empty());
    // The id follows the `user-<index>` form that a `user_message` echo
    // without an input id also gets.
    let entry = app.entries.last().unwrap();
    assert_eq!(entry.id, "user-1");
    assert_eq!(entry.kind, Some(EntryKind::User));
    assert_eq!(entry.raw, "你好");
}

#[test]
fn a_plain_line_dispatched_during_a_turn_waits_for_the_next_turn() {
    let (mut app, remote) = attached();
    let backend = Backend::Attach(&remote);
    let cancel = CancellationToken::new();
    app.start_turn();

    // Attached: the server queues the prompt and the transcript says so.
    assert_eq!(
        app.dispatch_line("服务器排队", &backend, &cancel),
        Some(Action::Prompt("服务器排队".into()))
    );
    assert_eq!(
        app.entries.last().unwrap().raw,
        "Queued as the next turn (Ctrl+U withdraws it)."
    );
    assert!(queued(&app).is_empty());

    // Not attached: the line waits in the local queue.
    app.attached = false;
    assert_eq!(app.dispatch_line("本地排队", &backend, &cancel), None);
    assert_eq!(queued(&app), vec![QueuedItem::Prompt("本地排队".into())]);
}

#[test]
fn a_queued_prompt_is_a_queued_delivery_only_without_attachment() {
    let (mut app, remote) = attached();
    let backend = Backend::Attach(&remote);
    let cancel = CancellationToken::new();
    app.queued_input.queue("排队的文字".into(), None);
    assert_eq!(
        app.submit_queued_input(&backend, &cancel),
        Some(Action::Prompt("排队的文字".into()))
    );
    assert!(queued(&app).is_empty());

    app.attached = false;
    app.queued_input.queue("本地排队".into(), None);
    assert_eq!(
        app.submit_queued_input(&backend, &cancel),
        Some(Action::QueuedPrompt("本地排队".into()))
    );
}

#[test]
fn attached_text_stays_in_the_editor_while_a_command_is_queued() {
    let (mut app, remote) = attached();
    app.queued_input.queue("/compact".into(), None);
    assert_eq!(
        submit(&mut app, &Backend::Attach(&remote), "还在编辑"),
        None
    );
    assert_eq!(draft(&app), "还在编辑");
    assert_eq!(queued(&app), vec![QueuedItem::Command("/compact".into())]);
    assert_eq!(app.next_action(), None);
}

#[tokio::test]
async fn text_entered_during_a_turn_is_guidance_even_with_an_input_queued() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    let backend = Backend::Local(&controller);
    app.start_turn();
    assert_eq!(submit(&mut app, &backend, "/queue 下一轮"), None);
    assert_eq!(submit(&mut app, &backend, "改变方向"), None);

    let records = controller.input_submissions().unwrap();
    let guidance = records
        .iter()
        .find(|record| record.text == "改变方向")
        .expect("guidance record");
    assert_eq!(guidance.provenance.delivery, InputDelivery::Steering);
    assert_eq!(app.queued_input.items().count(), 1);
    assert_eq!(app.queued_input.text(), Some("下一轮"));
    assert!(app.requests.iter().any(|(_, request)| matches!(
        request,
        Request::Command(backend::Command::AdmitLocalInput { text, input_id })
            if text == "改变方向" && *input_id == guidance.id
    )));
}

#[tokio::test]
async fn a_direct_local_record_is_shown_at_once_with_its_id_and_status() {
    let (_workspace, _sessions, controller, mut app) = local().await;
    let id = app
        .prepare_local_text(&controller, "直接发送", InputDelivery::Direct)
        .unwrap();
    let record = controller
        .input_submissions()
        .unwrap()
        .into_iter()
        .find(|record| record.id == id)
        .expect("saved record");
    assert_eq!(record.text, "直接发送");

    // `[ID] source / delivery / status`, as status notices show it.
    let entry = app.entries.last().unwrap();
    assert_eq!(entry.id, format!("input-{id}"));
    assert_eq!(entry.input_id, id);
    assert_eq!(entry.kind, Some(EntryKind::User));
    assert_eq!(entry.raw, "直接发送");
    assert_eq!(entry.input_label, format!("[{id}] Tui / Direct / pending"));

    // Queued and steering records are not transcript entries before delivery.
    let before = app.entries.len();
    for delivery in [InputDelivery::Queued, InputDelivery::Steering] {
        assert!(
            app.prepare_local_text(&controller, "稍后", delivery)
                .is_some()
        );
    }
    assert_eq!(app.entries.len(), before);
}

fn suggestions_for(app: &mut App, line: &str) -> Vec<(String, String)> {
    app.composer.set_input(line);
    app.suggestions()
        .into_iter()
        .map(|suggestion| (suggestion.replacement, suggestion.description))
        .collect()
}

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(replacement, description)| (replacement.to_string(), description.to_string()))
        .collect()
}

#[test]
fn skill_completions_follow_the_argument_being_typed() {
    let (mut app, _remote) = attached();
    app.skill_names = vec!["review".into(), "release".into(), "测试".into()];
    let show = "show skill details";
    let choose = "choose a skill to set";
    let state = "set skill state";

    assert_eq!(
        suggestions_for(&mut app, "/skill"),
        pairs(&[("/skill", "list skills, show one, or set enabled state")])
    );
    assert_eq!(
        suggestions_for(&mut app, "/skill "),
        pairs(&[
            ("/skill review", show),
            ("/skill release", show),
            ("/skill 测试", show),
            (
                "/skill set <name> enabled|disabled",
                "set a skill enabled state"
            ),
        ])
    );
    assert_eq!(
        suggestions_for(&mut app, "/skill re"),
        pairs(&[("/skill review", show), ("/skill release", show)])
    );
    assert_eq!(
        suggestions_for(&mut app, "/skill set "),
        pairs(&[
            ("/skill set review", choose),
            ("/skill set release", choose),
            ("/skill set 测试", choose),
        ])
    );
    assert_eq!(
        suggestions_for(&mut app, "/skill set 测"),
        pairs(&[("/skill set 测试", choose)])
    );
    assert_eq!(
        suggestions_for(&mut app, "/skill set 测试 "),
        pairs(&[
            ("/skill set 测试 enabled", state),
            ("/skill set 测试 disabled", state),
        ])
    );
    assert_eq!(
        suggestions_for(&mut app, "/skill set review dis"),
        pairs(&[("/skill set review disabled", state)])
    );
    assert!(suggestions_for(&mut app, "/skill set review disabled now").is_empty());
}
