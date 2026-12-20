//! The trace of the current session: availability, the span text, the
//! running state of sub-agent files and the parsed-file cache.

use super::*;
use otto_transcript::trace::{ContentSection, SpanContent, SpanKind, SpanStatus};
use otto_transcript::turn::{TURN_CUSTOM_TYPE, TurnRecord, TurnTrigger, encode_turn_record};

async fn start_turn(controller: &Controller, turn_id: &str) {
    let record = TurnRecord::started(turn_id, TurnTrigger::User, 1, None);
    otto_transcript::Session::append_custom(
        &controller.current_session(),
        TURN_CUSTOM_TYPE,
        &encode_turn_record(&record),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_running_subagent_file_is_a_running_span_with_its_prompt_as_text() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    controller
        .current_session()
        .append(user("look around"))
        .await
        .unwrap();
    start_turn(&controller, "turn-aaaa").await;
    let parent_path = controller.info().session_path;
    let (child, child_path) = child_store(Path::new(&parent_path), "t1", None);
    child
        .append_custom(
            "otto.task_spec",
            r#"{"id":"t1","description":"inspect files","prompt":"list the files"}"#,
        )
        .await
        .unwrap();
    let tasks = controller.subagent_tasks().expect("sub-agents enabled");
    let task = tasks
        .add(
            otto_subagent::tasks::Task {
                prompt: "list the files".into(),
                session_path: child_path,
                ..Default::default()
            },
            Some(CancellationToken::new()),
            None,
        )
        .unwrap();
    assert_eq!(task.id, "t1");
    tasks.mark_running(&task.id, chrono::Utc::now());

    let trace = controller.trace().unwrap();
    assert_eq!(trace.session_id, controller.info().session_id);
    assert_eq!(trace.turns.len(), 1);
    let turn = &trace.turns[0];
    assert_eq!(turn.id, "turn-aaaa");
    assert_eq!(turn.status, SpanStatus::Interrupted, "no operation runs");
    assert_eq!(turn.children.len(), 1, "{:?}", turn.children);
    let agent = &turn.children[0];
    assert_eq!(agent.id, "t1");
    assert_eq!(agent.kind, SpanKind::Subagent);
    assert_eq!(agent.label, "agent t1 \"inspect files\"");
    assert_eq!(agent.task_id, "t1");
    assert_eq!(
        agent.status,
        SpanStatus::Running,
        "the registry lists the task of this file as running"
    );

    assert_eq!(
        controller.trace_span("t1").unwrap(),
        Some(SpanContent {
            span_id: "t1".into(),
            sections: vec![ContentSection {
                title: "prompt".into(),
                text: "list the files".into(),
            }],
        })
    );
    assert_eq!(controller.trace_span("missing").unwrap(), None);
}

#[tokio::test]
async fn the_trace_is_refused_when_dynamic_content_is_unavailable() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let builder = builder(workspace.path(), sessions.path());
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    session.append(user("hello")).await.unwrap();
    let runner = builder.build_runner(&session, &runtime).await.unwrap();
    let info = builder.runtime_info(&runtime);
    let controller = Controller::new(builder, false, session, runner, info);
    assert_eq!(
        controller.trace().unwrap_err(),
        "the session trace is not available"
    );
    assert_eq!(
        controller.trace_span("t1").unwrap_err(),
        "the session trace is not available"
    );
}

/// The cache key of a parsed session file is its length and modification
/// time: a rewrite that keeps both is served from the cache, and a new
/// modification time makes the file parse again.
#[tokio::test]
async fn the_parsed_file_is_reused_until_its_length_or_modification_time_changes() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = controller(workspace.path(), sessions.path()).await;
    controller
        .current_session()
        .append(user("hello"))
        .await
        .unwrap();
    start_turn(&controller, "turn-aaaa").await;
    let path = PathBuf::from(controller.info().session_path);
    let turn_ids = |controller: &Controller| -> Vec<String> {
        controller
            .trace()
            .unwrap()
            .turns
            .into_iter()
            .map(|turn| turn.id)
            .collect()
    };
    assert_eq!(turn_ids(&controller), ["turn-aaaa"]);

    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let rewritten = text.replace("turn-aaaa", "turn-bbbb");
    assert_eq!(rewritten.len(), text.len());
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.write_all(rewritten.as_bytes()).unwrap();
        file.set_modified(modified).unwrap();
    }
    assert_eq!(
        turn_ids(&controller),
        ["turn-aaaa"],
        "same length and modification time: the cached parse is used"
    );

    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified + Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        turn_ids(&controller),
        ["turn-bbbb"],
        "a new modification time parses the file again"
    );
}
