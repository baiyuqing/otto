//! Slash-command dispatch, `/session`, `/model`, `/thinking`, `/sandbox`,
//! `/compact` and the line reader, each asserted on exact output. Every
//! input here is a slash command, so no provider is called.

use super::*;
use otto_sandbox::info::{SandboxInfo, SandboxReason};

const MODELS: &str = concat!(
    "default_model = \"alpha/gpt-alpha\"\n\n[providers.alpha]\ntype = \"openai-compatible\"\n",
    "base_url = \"https://a.example/v1\"\n\n[providers.beta]\ntype = \"openai-compatible\"\n",
    "base_url = \"https://b.example/v1\"\n"
);

/// The text after the last prompt marker that precedes `marker`, up to the
/// next prompt marker: the output of one command.
fn output_of<'a>(stdout: &'a str, marker: &str) -> &'a str {
    let start = stdout
        .find(marker)
        .unwrap_or_else(|| panic!("{marker} missing from {stdout}"));
    let end = stdout[start..]
        .find(USER_MARK)
        .map_or(stdout.len(), |offset| start + offset);
    &stdout[start..end]
}

async fn controller_with_sandbox(
    workspace: &Path,
    sessions: &Path,
    sandbox: SandboxInfo,
) -> Controller {
    let mut builder = fixtures::builder(workspace, sessions);
    builder.sandbox_info = sandbox;
    let runtime = fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("runner");
    let info = builder.runtime_info(&runtime);
    Controller::new(builder, true, session, runner, info)
}

#[tokio::test]
async fn session_prints_a_name_and_a_sandbox_reason_only_when_present() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let details = |info: otto_controller::Info| {
        format!(
            "ID: {}\nPath: {}\nProvider: alpha\nModel: gpt-alpha\nThinking: default\nSandbox: {}\n",
            info.session_id,
            info.session_path,
            info.sandbox.summary()
        )
    };
    let before = details(controller.info());

    let (stdout, stderr, result) =
        session("/session\n/rename notes\n/session\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, "");
    // Renaming writes the session file, so the second block has its path.
    let renamed = format!("{}Name: notes\n", details(controller.info()));
    let blocks: Vec<&str> = stdout
        .split(USER_MARK)
        .filter(|block| block.starts_with("ID: "))
        .collect();
    assert_eq!(blocks, [before, renamed]);

    let unavailable = SandboxInfo::unavailable(SandboxReason::SeatbeltMissing);
    let controller = controller_with_sandbox(workspace.path(), sessions.path(), unavailable).await;
    let (stdout, _, result) = session("/session\n/exit\n", &controller).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(
        output_of(&stdout, "ID: ").ends_with("\nSandbox reason: seatbelt-missing\n"),
        "{stdout}"
    );
}

#[tokio::test]
async fn sandbox_prints_the_reason_line_only_for_an_unavailable_sandbox() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let (stdout, _, result) = session("/sandbox\n/exit\n", &controller).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(!stdout.contains("Sandbox reason:"), "{stdout}");

    let unavailable = SandboxInfo::unavailable(SandboxReason::SeatbeltMissing);
    let (control, _) =
        otto_sandbox::control::FakeSandbox::new(unavailable.clone(), unavailable, None);
    let controller = controller.with_sandbox_control(control);
    let (stdout, _, result) = session("/sandbox\n/exit\n", &controller).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(
        stdout.contains("Sandbox reason: seatbelt-missing\n"),
        "{stdout}"
    );
}

#[tokio::test]
async fn delete_cancel_is_silent_and_another_argument_is_unknown() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;

    let (_, stderr, result) = session("/delete cancel\n/delete later\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, "unknown command: /delete later\n");
}

#[tokio::test]
async fn thinking_shows_sets_and_rejects_extra_levels() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;

    let (stdout, stderr, result) = session("/thinking\n/thinking high\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, "");
    assert!(
        stdout.contains(&format!(
            "{USER_MARK}Thinking: default\n{USER_MARK}Thinking: high\n{USER_MARK}"
        )),
        "{stdout}"
    );
    assert_eq!(controller.info().thinking, "high");

    let (_, _, result) = session("/thinking low medium\n", &controller).await;
    let error = result.expect_err("two levels");
    assert!(is_command_error(&error, "/thinking"), "{error:?}");
    assert_eq!(error.to_string(), "usage: /thinking [LEVEL] [--save]");
}

#[tokio::test]
async fn model_switch_applies_thinking_and_saves_it_only_with_save() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    std::fs::write(controller.config_path(), MODELS).expect("write config");

    let (stdout, stderr, result) =
        session("/model beta/gpt-beta --thinking high\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, "");
    let id = controller.info().session_id;
    assert_eq!(
        output_of(&stdout, "Switched to model"),
        format!(
            "Switched to model beta/gpt-beta (type openai-compatible, thinking high). Set as default model.\nSession: {id}\n"
        )
    );
    let config = std::fs::read_to_string(controller.config_path()).expect("config");
    assert!(!config.contains("thinking"), "{config}");

    let (stdout, stderr, result) = session(
        "/model alpha/gpt-alpha --save --thinking low\n/exit\n",
        &controller,
    )
    .await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, "");
    assert_eq!(
        output_of(&stdout, "Switched to model"),
        format!(
            "Switched to model alpha/gpt-alpha (type openai-compatible, thinking low). Set as default model.\nSaved thinking to model.\nSession: {id}\n"
        )
    );
    let config = std::fs::read_to_string(controller.config_path()).expect("config");
    assert!(config.contains("thinking = \"low\""), "{config}");
}

#[tokio::test]
async fn model_save_without_thinking_saves_no_thinking() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    std::fs::write(controller.config_path(), MODELS).expect("write config");

    let (stdout, _, result) = session("/model beta/gpt-beta --save\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert!(!stdout.contains("Saved thinking"), "{stdout}");
    let config = std::fs::read_to_string(controller.config_path()).expect("config");
    assert!(!config.contains("thinking"), "{config}");
}

#[tokio::test]
async fn model_with_two_selectors_is_a_usage_error() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    std::fs::write(controller.config_path(), MODELS).expect("write config");

    let (_, _, result) = session("/model alpha/gpt-alpha beta/gpt-beta\n", &controller).await;

    let error = result.expect_err("two selectors");
    assert!(is_command_error(&error, "/model"), "{error:?}");
    assert_eq!(
        error.to_string(),
        "usage: /model [provider/model_id] [--thinking LEVEL] [--save]"
    );
    assert_eq!(controller.info().model, "gpt-alpha");
}

#[tokio::test]
async fn permissions_and_its_alias_print_the_approval_controls() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let line = controller.permissions_command("").expect("permissions");

    let (stdout, stderr, result) = session("/permissions\n/auto\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout.matches(&format!("{USER_MARK}{line}\n")).count(),
        2,
        "{stdout}"
    );
}

async fn controller_with_auth_path(
    workspace: &Path,
    sessions: &Path,
    auth_path: &Path,
) -> Controller {
    let mut builder = fixtures::builder(workspace, sessions);
    builder.shared_mut().auth_path = auth_path.to_string_lossy().into_owned();
    let runtime = fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("runner");
    let info = builder.runtime_info(&runtime);
    Controller::new(builder, true, session, runner, info)
}

#[tokio::test]
async fn login_and_logout_dispatch_and_logout_takes_no_argument() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let home = tempfile::tempdir().expect("home");
    let path = otto_auth::path_for_home(home.path());
    let controller = controller_with_auth_path(workspace.path(), sessions.path(), &path).await;

    let (stdout, stderr, result) =
        session("/login status\n/logout\n/logout now\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert!(
        stdout.contains(&format!(
            "{USER_MARK}Not signed in to ChatGPT. Run 'otto login'.\n{USER_MARK}Not signed in to ChatGPT.\n{USER_MARK}{USER_MARK}"
        )),
        "{stdout}"
    );
    assert_eq!(stderr, "unknown command: /logout now\n");
}

#[tokio::test]
async fn approve_always_refuses_a_request_that_grants_one_operation() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let service = controller.approval_service();
    service
        .set_mode(&controller.approval_scope(), ApprovalMode::Manual)
        .expect("mode");
    let request = service
        .create(otto_approval::Proposal {
            kind: otto_core::approval::Kind::Confirmation,
            authority: otto_core::approval::Authority::Consent,
            scope: controller.approval_scope(),
            subject: otto_core::approval::Subject {
                tool_call_id: "call-1".into(),
                source: "conversation".into(),
                id: "operation-1".into(),
                version: "v1".into(),
                details: "Synthetic details".into(),
            },
            title: "Review".into(),
            reason: "Before proceeding".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .expect("create");

    let (_, _, result) = session(&format!("/approve {} always\n", request.id), &controller).await;

    let error = result.expect_err("a one-operation grant");
    assert!(is_command_error(&error, "/approve"), "{error:?}");
    assert_eq!(
        error.to_string(),
        "This request grants only one operation; persistent changes need their own review."
    );
    let stored = service
        .get(
            &request.id,
            &request.scope.workspace,
            Some(&request.scope.session_id),
        )
        .expect("get");
    assert_eq!(stored.state, otto_core::approval::State::Pending);
}

#[tokio::test]
async fn compact_of_an_empty_session_prints_one_no_op_line() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;

    let (stdout, stderr, result) = session("/compact\n/exit\n", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, "");
    assert!(
        stdout.contains(&format!("{USER_MARK}\n[context] no-op\n{USER_MARK}")),
        "{stdout}"
    );
    assert_eq!(stdout.matches("[context]").count(), 1, "{stdout}");
}

#[tokio::test]
async fn compact_while_another_operation_runs_reports_the_error_once() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let busy = controller.begin_operation().expect("admission");

    let (_, stderr, result) = session("/compact\n", &controller).await;
    drop(busy);

    let error = result.expect_err("a busy controller");
    assert!(is_command_error(&error, "/compact"), "{error:?}");
    assert_eq!(error.to_string(), otto_controller::PROMPT_ACTIVE);
    assert_eq!(stderr, format!("{}\n", otto_controller::PROMPT_ACTIVE));
}

#[test]
fn token_counts_of_one_thousand_and_more_use_the_k_suffix() {
    for (tokens, text) in [(999, "999"), (1000, "1k"), (1999, "1k"), (2000, "2k")] {
        assert_eq!(
            compaction_line(&CompactionResult {
                tokens_before: Some(tokens),
                ..CompactionResult::default()
            }),
            format!("\n[context] compacted {text} tokens\n")
        );
    }
}

#[tokio::test]
async fn a_last_line_without_a_newline_keeps_its_last_byte() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;

    let (stdout, stderr, result) = session("/session\n/exit", &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, "", "/exit without a newline is still /exit");
    assert_eq!(stdout.matches(USER_MARK).count(), 2, "{stdout}");
}

#[tokio::test]
async fn a_line_of_exactly_one_mebibyte_is_accepted() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    let line = format!("/{}", "x".repeat(MAX_INPUT_BYTES - 1));

    let (_, stderr, result) = session(&format!("{line}\r\n/exit\n"), &controller).await;

    assert!(result.is_ok(), "{result:?}");
    assert_eq!(stderr, format!("unknown command: {line}\n"));
}

#[test]
fn command_errors_match_only_their_own_command() {
    let error = Error::Command {
        command: "/model".into(),
        message: "failed".into(),
    };
    assert!(is_command_error(&error, "/model"));
    assert!(!is_command_error(&error, "/login"));
    assert!(!is_command_error(&Error::Cancelled, "/model"));
}

#[test]
fn only_the_store_sentinel_marks_a_fatal_persistence_failure() {
    let persist = |message: &str| AgentError::Persist {
        kind: "user message".into(),
        source: otto_core::session_error::SessionError::Persist(message.into()),
    };
    assert!(is_fatal_persistence(&persist(
        "fatal session persistence failure: disk full"
    )));
    assert!(!is_fatal_persistence(&persist("disk full")));
    assert!(!is_fatal_persistence(&AgentError::Other(
        "fatal session persistence failure".into()
    )));
}
