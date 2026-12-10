//! End-to-end coverage of the built `otto` binary with `--sandbox off`.
//!
//! The counterpart to `binary_e2e`, which covers the Seatbelt path on macOS.
//! This one runs on every target, because `off` is the one execution mode
//! every target has — and on a target with no confined driver it is the only
//! way to run `bash` at all, so this is the run that proves the binary works
//! there end to end.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

mod binary_harness;
use otto::fixtures::scripted_provider::{Script, serve, text_reply, tool_call_reply};

fn configure(home: &std::path::Path, base_url: &str) {
    std::fs::create_dir_all(home.join("Library/Caches")).expect("cache base");
    let config_dir = home.join(".config/otto");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::write(
        config_dir.join("config.toml"),
        binary_harness::model_config(base_url, "OTTO_API_KEY"),
    )
    .expect("write config");
}

/// One `otto --prompt` run in `home`/`workspace` with `sandbox`, answered by a
/// scripted provider. Returns (stdout, stderr, success).
fn run_prompt(
    home: &std::path::Path,
    workspace: &std::path::Path,
    sandbox: &str,
    replies: Vec<String>,
    served: Arc<AtomicUsize>,
) -> (String, String, bool) {
    let (base_url, _requests) = serve(Script { replies, served });
    run_prompt_at(home, workspace, sandbox, &base_url)
}

fn run_prompt_at(
    home: &std::path::Path,
    workspace: &std::path::Path,
    sandbox: &str,
    base_url: &str,
) -> (String, String, bool) {
    configure(home, base_url);

    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_otto"));
    command
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("SHELL", "/bin/sh")
        .env("OTTO_API_KEY", "sk-e2e-not-a-real-key")
        .arg("--cwd")
        .arg(workspace)
        .arg("--sandbox")
        .arg(sandbox)
        .arg("--prompt")
        .arg("run the tool calls");
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", tmpdir);
    }
    let output = command.output().expect("run the otto binary");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.success(),
    )
}

#[test]
fn the_binary_runs_a_turn_with_process_and_write_when_the_sandbox_is_off() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let served = Arc::new(AtomicUsize::new(0));

    std::fs::write(
        workspace.path().join("Makefile"),
        "check:\n\t@echo hello-unconfined\n",
    )
    .unwrap();
    let (stdout, stderr, success) = run_prompt(
        home.path(),
        workspace.path(),
        "off",
        vec![
            tool_call_reply(
                "call-1",
                "run_process",
                r#"{"program":"make","args":["check"]}"#,
            ),
            tool_call_reply(
                "call-2",
                "write",
                r#"{"path":"notes.txt","content":"written by the agent\n"}"#,
            ),
            text_reply("all done"),
        ],
        Arc::clone(&served),
    );

    assert!(success, "stdout:\n{stdout}\nstderr:\n{stderr}");
    // The mode is unsafe, so it says so on every run.
    assert!(
        stderr.contains("warning: sandbox is off; bash runs unsandboxed"),
        "stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("bash is unavailable"),
        "bash must exist with the sandbox off:\n{stderr}"
    );
    assert!(
        stdout.contains("[tool] run_process (call-1)"),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("[tool result] Completed (operation op_")
            && stdout.contains("): wrote notes.txt (21 bytes)"),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("all done"), "stdout:\n{stdout}");

    let written = std::fs::read_to_string(workspace.path().join("notes.txt"))
        .expect("the write tool created notes.txt");
    assert_eq!(written, "written by the agent\n");
    assert_eq!(served.load(Ordering::SeqCst), 3, "stdout:\n{stdout}");
}

#[test]
fn bash_stdout_and_log_excerpts_reach_the_next_wire_request_only() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let (base_url, requests) = serve(Script {
        replies: vec![
            tool_call_reply(
                "bash-probe",
                "run_process",
                r#"{"program":"make","args":["check"],"return_stdout":true}"#,
            ),
            tool_call_reply(
                "read-probe",
                "read",
                r#"{"path":"$BASH_STDOUT_LOG","offset":1,"limit":1}"#,
            ),
            tool_call_reply("regular-read", "read", r#"{"path":"README.md"}"#),
            text_reply("done"),
        ],
        served: Arc::new(AtomicUsize::new(0)),
    });
    std::fs::write(workspace.path().join("README.md"), "read fixture\n").unwrap();
    std::fs::write(
        workspace.path().join("Makefile"),
        "check:\n\t@printf '%s%s\\n' copper -bookmark\n",
    )
    .unwrap();
    let (stdout, stderr, success) = run_prompt_at(home.path(), workspace.path(), "off", &base_url);
    assert!(success, "stdout:\n{stdout}\nstderr:\n{stderr}");

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    let tool_output = |request: &str, id: &str| {
        let body: serde_json::Value = serde_json::from_str(request).expect("wire request");
        body["messages"]
            .as_array()
            .expect("wire messages")
            .iter()
            .find(|message| message["role"] == "tool" && message["tool_call_id"] == id)
            .expect("wire tool result")["content"]
            .as_str()
            .expect("wire tool result content")
            .to_owned()
    };
    let live = tool_output(&requests[1], "bash-probe");
    let history = tool_output(&requests[2], "bash-probe");
    assert!(live.contains("\nstdout:\ncopper-bookmark\n"), "{live}");
    assert!(history.contains("exit_code: 0"), "{history}");
    assert!(!history.contains("copper-bookmark"), "{history}");
    assert_eq!(tool_output(&requests[2], "read-probe"), "copper-bookmark\n");
    let read_history = tool_output(&requests[3], "read-probe");
    assert!(
        read_history.contains("Read Bash log excerpt"),
        "{read_history}"
    );
    assert!(!requests[3].contains("copper-bookmark"));
}

/// The fail-closed rule on a target with no confined driver: `auto` leaves no
/// `bash` tool at all, says why, and the run still completes with the file
/// tools. Only the explicit `off` above opens command execution.
#[test]
#[cfg(not(target_os = "macos"))]
fn without_a_confined_driver_bash_is_unavailable_but_file_tools_still_run() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let served = Arc::new(AtomicUsize::new(0));

    let (stdout, stderr, success) = run_prompt(
        home.path(),
        workspace.path(),
        "auto",
        vec![
            tool_call_reply(
                "call-1",
                "write",
                r#"{"path":"notes.txt","content":"written by the agent\n"}"#,
            ),
            text_reply("all done"),
        ],
        Arc::clone(&served),
    );

    assert!(success, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stderr.contains("bash is unavailable because the configured sandbox could not be established (reason: unsupported-platform)"),
        "stderr:\n{stderr}"
    );
    assert!(
        stdout.contains("[tool result] Completed (operation op_")
            && stdout.contains("): wrote notes.txt (21 bytes)"),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("notes.txt")).expect("notes.txt"),
        "written by the agent\n"
    );
    assert_eq!(served.load(Ordering::SeqCst), 2, "stdout:\n{stdout}");
}

#[test]
fn workspace_move_continues_the_same_session_and_executes_in_the_new_directory() {
    let home = tempfile::tempdir().unwrap();
    let parent = tempfile::tempdir().unwrap();
    let original = parent.path().join("original");
    std::fs::create_dir(&original).unwrap();
    let (_, stderr, ok) = run_prompt(
        home.path(),
        &original,
        "off",
        vec![text_reply("first turn")],
        Arc::new(AtomicUsize::new(0)),
    );
    assert!(ok, "{stderr}");
    let identity = otto_session::workspace::read(&original).unwrap().unwrap();
    let root = home.path().join(".otto/sessions");
    let first = otto_session::list(&root, original.to_str().unwrap(), "", 20).unwrap();
    let session_id = first.sessions[0].id.clone();
    let session_path = first.sessions[0].path.clone();
    let transcript_before = std::fs::read(&session_path).unwrap();
    let moved = parent.path().join("moved");
    std::fs::rename(&original, &moved).unwrap();

    let (base_url, _requests) = serve(Script {
        replies: vec![
            tool_call_reply(
                "write-after-move",
                "write",
                r#"{"path":"after-move.txt","content":"new directory"}"#,
            ),
            text_reply("continued turn"),
        ],
        served: Arc::new(AtomicUsize::new(0)),
    });
    configure(home.path(), &base_url);
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_otto"));
    command
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("SHELL", "/bin/sh")
        .env("OTTO_API_KEY", "sk-e2e-not-a-real-key")
        .arg("--cwd")
        .arg(&moved)
        .arg("--sandbox")
        .arg("off")
        .arg("--continue")
        .arg("--prompt")
        .arg("continue after move");
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", tmpdir);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("continued turn"));
    assert_eq!(
        std::fs::read_to_string(moved.join("after-move.txt")).unwrap(),
        "new directory"
    );
    assert_eq!(
        otto_session::workspace::read(&moved).unwrap().unwrap().id,
        identity.id
    );
    let listed = otto_session::list(&root, moved.to_str().unwrap(), "", 20).unwrap();
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].id, session_id);
    assert_eq!(listed.sessions[0].path, session_path);
    assert!(
        std::fs::read(&session_path)
            .unwrap()
            .starts_with(&transcript_before)
    );
}

/// `otto delete <id> --force` is dispatched before model startup: the run has
/// no provider configuration and still deletes the session and exits 0.
///
/// `otto delete` takes no `--cwd`; it uses the process working directory as
/// the workspace and writes `.otto/workspace.json` there. The binary runs
/// with a temporary working directory so the test leaves the source tree
/// unchanged.
#[test]
fn delete_is_dispatched_before_model_startup_in_the_process_working_directory() {
    use otto_core::session::{CURRENT_VERSION, Header};

    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let workspace_path = std::fs::canonicalize(workspace.path()).expect("canonical workspace");
    let storage = otto::runtime::storage::Storage::default();
    let session = storage
        .sessions()
        .create_lazy(
            &home.path().join(".otto/sessions"),
            Header {
                version: CURRENT_VERSION,
                id: "dispatch-id".into(),
                workspace: workspace_path.to_string_lossy().into_owned(),
                created_at: chrono::Utc::now(),
                provider: "openai-compatible".into(),
                profile: "local".into(),
                model: "test-model".into(),
            },
            None,
        )
        .expect("create session");
    session.rename("dispatch").expect("rename");
    let session_file = session.path();
    session.close().expect("close");
    assert!(std::path::Path::new(&session_file).exists());

    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_otto"));
    command
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .current_dir(&workspace_path)
        .args(["delete", "dispatch-id", "--force"]);
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", tmpdir);
    }
    let output = command.output().expect("run the otto binary");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("Permanently deleted session: dispatch-id"),
        "{stderr}"
    );
    assert!(!std::path::Path::new(&session_file).exists());
    assert!(workspace_path.join(".otto/workspace.json").exists());
}
