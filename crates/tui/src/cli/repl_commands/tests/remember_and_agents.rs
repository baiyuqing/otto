//! `/remember` usage errors and the 50-row bound of `/agents`.

use super::*;

/// A `/remember` without text is a usage error: the usage line goes to
/// stderr and the loop continues.
#[tokio::test(flavor = "multi_thread")]
async fn remember_without_text_prints_the_usage_and_continues() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = otto_controller::fixtures::controller_with_memory_service(
        workspace.path(),
        sessions.path(),
        Arc::new(AcceptingMemory),
    )
    .await;

    let (stdout, stderr) = session("/remember\n/session\n/exit\n", &controller).await;

    assert_eq!(
        stderr,
        "usage: /remember [--scope user|workspace] [--kind K] [--key K] <text>\n"
    );
    assert!(
        stdout.contains("\nProvider: alpha\n"),
        "/session ran after it: {stdout}"
    );
}

#[tokio::test]
async fn agents_lists_only_the_latest_fifty_recorded_tasks() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let store = Arc::new(record::Store::open_in_memory().expect("store"));
    let mut builder = fixtures::builder(workspace.path(), sessions.path());
    builder.shared_mut().task_recorder = Some(Arc::clone(&store) as _);
    let runtime = fixtures::initial_runtime(&builder);
    let session_handle = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session_handle, &runtime)
        .await
        .expect("runner");
    let info = builder.runtime_info(&runtime);
    let controller = Controller::new(builder, true, session_handle, runner, info);
    let context = record::TaskContext {
        parent_session: "parent-session".into(),
        parent_session_path: "/sessions/parent.jsonl".into(),
        workspace: "/work".into(),
        pid: 4_294_967_294,
        process_started_at: "2026-09-25T10:00:00Z".into(),
    };
    let start = chrono::DateTime::parse_from_rfc3339("2026-09-25T10:00:00Z")
        .expect("time")
        .with_timezone(&Utc);
    for index in 0..51 {
        record::Recorder::upsert(
            &*store,
            &context,
            &Task {
                id: format!("t{index}"),
                description: format!("recorded task {index}"),
                status: TaskStatus::Succeeded,
                created_at: Some(start + chrono::Duration::seconds(index)),
                ..Task::default()
            },
        );
    }

    let (stdout, _) = session("/agents\n/exit\n", &controller).await;

    let rows: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains("recorded task "))
        .collect();
    assert_eq!(rows.len(), 50, "{stdout}");
    assert!(
        !stdout.contains("recorded task 0\n"),
        "the oldest row is left out: {stdout}"
    );
    assert!(stdout.contains("recorded task 50\n"), "{stdout}");
}
