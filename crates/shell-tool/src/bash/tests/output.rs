//! Tests for output caps, previews, exit status and sandbox denials.

use super::*;

#[tokio::test]
async fn the_definitions_describe_the_read_denylist_and_no_private_home() {
    let read_note = "Sandboxed commands read every path except the sandbox read denylist (credential and personal-data locations).";
    let read_path_description = "Request user approval to permanently allow reading one absolute existing path that the sandbox read denylist covers, before running this command inside the sandbox";
    for definition in [bash_definition(), bash_definition_with_approvals()] {
        assert!(
            definition.description.contains(read_note),
            "{}",
            definition.description
        );
        assert!(!definition.description.contains("HOME"));
        assert!(!definition.description.contains("private sandbox directory"));
    }
    let schema = serde_json::to_value(bash_definition_with_approvals()).unwrap();
    let schema = schema.to_string();
    assert!(schema.contains(read_path_description), "{schema}");
}

#[tokio::test]
async fn the_definition_is_the_shared_schema() {
    let (_dir, workspace) = temp_workspace();
    let tool = bash(&workspace, Arc::new(FakeExecutor::default()), &[], 1, &[]);
    assert_eq!(
        serde_json::to_value(tool.definition()).unwrap(),
        serde_json::to_value(bash_definition()).unwrap()
    );
}

#[tokio::test]
async fn it_delegates_the_exact_request_and_keeps_redaction_state_per_call() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(
        FakeExecutor::chunks(&["split-*", "secret"], &["problem"]).with_status(ExitStatus {
            code: 7,
            ..ExitStatus::default()
        }),
    );
    let tool = bash(
        &workspace,
        executor.clone(),
        &["FIRST=original", "SECOND=preserved"],
        1024,
        &["split-*secret"],
    );

    let first = run(&tool, "first command").await;
    assert!(!first.is_error, "{first:?}");
    let marker = stdout_body(&first.content);
    assert_eq!(marker.chars().count(), 1, "{first:?}");
    assert_ne!(marker, "*");
    assert!(!first.content.contains("split-*secret"));

    let second = run(&tool, "second command").await;
    assert!(!second.is_error, "{second:?}");
    assert_eq!(stdout_body(&second.content), marker);

    let expected: Vec<Request> = ["first command", "second command"]
        .iter()
        .map(|command| Request {
            argv: strings(&["/bin/sh", SHELL_FLAGS, command]),
            dir: workspace.root().to_path_buf(),
            env: strings(&["FIRST=original", "SECOND=preserved"]),
            report_denials: true,
            network_destination: None,
            session_destinations: Vec::new(),
            stdin: None,
            write_scope: otto_sandbox::WriteScope::Workspace,
        })
        .collect();
    assert_eq!(executor.requests(), expected);
}

#[tokio::test]
async fn it_caps_each_stream_independently_and_reports_the_exit_code() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(
        FakeExecutor::chunks(&["1234567890abcdef"], &["abcdefghijklmnop"]).with_status(
            ExitStatus {
                code: 7,
                signaled: false,
                signal: "must-be-ignored".to_owned(),
                ..Default::default()
            },
        ),
    );
    let tool = bash(&workspace, executor, &[], 12, &[]);
    let result = run(&tool, "ignored").await;
    assert!(!result.is_error);
    assert!(
        result
            .content
            .starts_with("stdout:\n123456\n[truncated: 4 bytes omitted]\nabcdef")
    );
    assert!(
        result
            .content
            .contains("stderr:\nabcdef\n[truncated: 4 bytes omitted]\nklmnop")
    );
    assert!(result.content.ends_with("exit_code: 7"));
    assert!(
        !result.content.contains("full_output"),
        "{}",
        result.content
    );
}

#[tokio::test]
async fn default_preview_caps_large_output_and_stores_no_log() {
    let (_dir, workspace) = temp_workspace();
    let text = format!(
        "{}failure detail in the middle\n{}final summary\n",
        "ok\n".repeat(2000),
        "ok\n".repeat(2000)
    );
    let executor = Arc::new(FakeExecutor::chunks(&[&text], &[]).with_status(ExitStatus {
        code: 1,
        ..Default::default()
    }));
    let tool = bash(&workspace, executor, &[], 51200, &[]);
    let result = run(&tool, "test").await;
    assert!(result.content.len() < 4600);
    assert!(!result.content.contains("failure detail in the middle"));
    assert!(result.content.contains("final summary"));
    assert!(result.content.ends_with("exit_code: 1"));
    assert!(result.persisted.is_none());
    assert!(!workspace.root().join(".otto").exists());
}

#[tokio::test(start_paused = true)]
async fn timeout_keeps_partial_output_and_execution_status() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::behaving(Box::new(|_, streams, cancel| {
        Box::pin(async move {
            streams
                .stdout
                .write_all(b"begin lots of partial output end")
                .unwrap();
            cancel.cancelled().await;
            (
                ExitStatus {
                    code: -1,
                    signaled: true,
                    signal: "killed".into(),
                    ..Default::default()
                },
                Err(Error::Cancelled),
            )
        })
    })));
    let tool = bash(&workspace, executor, &[], 8, &[]);
    let result = run(&tool, "test").await;
    assert!(
        result
            .content
            .contains("status: timed out after 3s; signal: killed")
    );
    assert_eq!(
        outcome(&result).disposition,
        otto_core::model::OperationDisposition::DeadlineExceeded
    );
    assert!(
        result
            .content
            .starts_with("stdout:\nbegi\n[truncated: 24 bytes omitted]\n end"),
        "{}",
        result.content
    );
}

#[tokio::test]
async fn a_signaled_exit_appends_the_signal() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::default().with_status(ExitStatus {
        code: -1,
        signaled: true,
        signal: "killed".to_owned(),
        ..Default::default()
    }));
    let tool = bash(&workspace, executor, &[], 1024, &[]);
    let result = run(&tool, "ignored").await;
    assert!(!result.is_error);
    assert_eq!(
        result.content,
        "stdout:\n\nstderr:\n\nexit_code: -1; signal: killed"
    );
}

#[tokio::test]
async fn proxy_failure_is_not_a_permission_denial() {
    let (_dir, workspace) = temp_workspace();
    let status = ExitStatus {
        code: 56,
        proxy_failure_codes: vec!["unverified_tunnel"],
        ..Default::default()
    };
    let executor = Arc::new(FakeExecutor::default().with_status(status));
    let tool = bash(&workspace, executor, &[], 1024, &[]);
    let result = run(&tool, "ignored").await;
    assert!(
        result
            .content
            .ends_with("exit_code: 56; sandbox_proxy_failure: unverified_tunnel")
    );
    assert!(!result.content.contains("sandbox_denied"));
}

fn denied_status(count: usize, omitted: usize, target: &str) -> ExitStatus {
    ExitStatus {
        code: 1,
        denials: (0..count)
            .map(|i| otto_sandbox::Denial {
                operation: "file-read-data".to_owned(),
                target: format!("{target}{i}"),
            })
            .collect(),
        denials_omitted: omitted,
        ..Default::default()
    }
}

#[tokio::test]
async fn denials_render_between_stderr_and_the_summary() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::default().with_status(denied_status(2, 0, "/x/")));
    let tool = bash(&workspace, executor, &[], 1024, &[]);
    let result = run(&tool, "ignored").await;
    assert_eq!(
        result.content,
        "stdout:\n\nstderr:\n\nsandbox_denied:\nfile-read-data /x/0\nfile-read-data /x/1\n\
note: denials can include harmless probes; compare exit status and stderr with the denied target before requesting more access.\n\
hint: if a denied read on the sandbox read denylist blocked the task, request a persistent exception with sandbox_read_path; do not escalate for an incidental probe\n\
exit_code: 1"
    );
}

#[tokio::test]
async fn omitted_denials_are_counted() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::default().with_status(denied_status(1, 3, "/x/")));
    let tool = bash(&workspace, executor, &[], 1024, &[]);
    let result = run(&tool, "ignored").await;
    assert!(
        result
            .content
            .contains("file-read-data /x/0\n[3 more omitted]\n\
note: denials can include harmless probes; compare exit status and stderr with the denied target before requesting more access.\n\
hint: if a denied read on the sandbox read denylist blocked the task"),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_denied_write_renders_no_read_hint() {
    let (_dir, workspace) = temp_workspace();
    let status = ExitStatus {
        code: 1,
        denials: vec![otto_sandbox::Denial {
            operation: "file-write-create".to_owned(),
            target: "/x/out".to_owned(),
        }],
        ..Default::default()
    };
    let tool = bash(
        &workspace,
        Arc::new(FakeExecutor::default().with_status(status)),
        &[],
        1024,
        &[],
    );
    let result = run(&tool, "ignored").await;
    assert!(
        result
            .content
            .lines()
            .any(|line| line.contains("file-write-create /x/out")),
        "{result:?}"
    );
    assert!(
        result.content.lines().any(|line| line == "exit_code: 1"),
        "{result:?}"
    );
    assert!(!result.content.contains("hint:"), "{result:?}");
    assert!(
        result
            .content
            .contains("note: denials can include harmless probes")
    );
    assert!(!result.content.contains("request a persistent exception"));
}

#[tokio::test]
async fn incidental_denial_on_success_does_not_suggest_escalation() {
    let (_dir, workspace) = temp_workspace();
    let status = ExitStatus {
        code: 0,
        denials: vec![otto_sandbox::Denial {
            operation: "file-read-data".to_owned(),
            target: "/x/probe".to_owned(),
        }],
        ..Default::default()
    };
    let tool = bash(
        &workspace,
        Arc::new(FakeExecutor::default().with_status(status)),
        &[],
        1024,
        &[],
    );
    let result = run(&tool, "ignored").await;
    assert!(result.content.contains("file-read-data /x/probe"));
    assert!(result.content.contains("exit_code: 0"));
    assert!(
        result
            .content
            .contains("do not escalate for an incidental probe")
    );
    assert!(!result.content.contains("or an elevated run"));
}

#[tokio::test]
async fn no_denials_render_no_section() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::default().with_status(denied_status(0, 0, "")));
    let tool = bash(&workspace, executor, &[], 1024, &[]);
    let result = run(&tool, "ignored").await;
    assert_eq!(result.content, "stdout:\n\nstderr:\n\nexit_code: 1");
}

#[tokio::test]
async fn denial_targets_are_redacted() {
    let (_dir, workspace) = temp_workspace();
    const SECRET: &str = "denied-secret-value";
    let executor = Arc::new(FakeExecutor::default().with_status(denied_status(1, 0, SECRET)));
    let tool = bash(&workspace, executor, &[], 1024, &[SECRET]);
    let result = run(&tool, "ignored").await;
    assert!(!result.content.contains(SECRET), "{result:?}");
    assert!(result.content.contains("sandbox_denied:"), "{result:?}");
}

#[tokio::test]
async fn the_signal_text_is_redacted_too() {
    let (_dir, workspace) = temp_workspace();
    const SECRET: &str = "signal-secret-value";
    let executor = Arc::new(FakeExecutor::default().with_status(ExitStatus {
        code: -1,
        signaled: true,
        signal: format!("killed-{SECRET}"),
        ..Default::default()
    }));
    let tool = bash(&workspace, executor, &[], 1024, &[SECRET]);
    let result = run(&tool, "ignored").await;
    assert!(!result.is_error);
    assert!(!result.content.contains(SECRET), "{result:?}");
    assert!(
        result
            .content
            .contains(&format!("signal: killed-{}", tool.redaction_marker)),
        "{result:?}"
    );
}

#[tokio::test]
async fn the_model_and_the_transcript_receive_the_same_bounded_output() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(
        FakeExecutor::chunks(
            &["passing test\n", "failed case: fixture-sensitive\n"],
            &["verbose diagnostic"],
        )
        .with_status(ExitStatus {
            code: 7,
            ..ExitStatus::default()
        }),
    );
    let tool = bash(&workspace, executor, &[], 51200, &["fixture-sensitive"]);
    let result = run(&tool, "test").await;

    assert_eq!(
        result.content,
        format!(
            "stdout:\npassing test\nfailed case: {}\n\nstderr:\nverbose diagnostic\nexit_code: 7",
            tool.redaction_marker
        )
    );
    assert!(result.persisted.is_none());
    assert!(!workspace.root().join(".otto").exists());
}

/// The manual quotes the denial note and the read-denial hint; a change to
/// either text must change the manual in the same commit.
#[test]
fn the_manual_quotes_the_denial_texts_exactly() {
    let manual = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/manual/shell-sandbox.md"),
    )
    .expect("shell sandbox manual");
    let manual = manual.split_whitespace().collect::<Vec<_>>().join(" ");
    for text in [execute::DENIAL_NOTE, execute::READ_DENIAL_HINT] {
        assert!(manual.contains(text), "manual does not quote: {text}");
    }
}
