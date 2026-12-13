//! End-to-end compact tool rows through the real terminal frontend.

use std::io::Write as _;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

mod binary_harness;
use binary_harness::pty::wait_for_screen_text;
use otto_application::fixtures::scripted_provider::{self, Script};

#[test]
fn compact_rows_show_actual_tool_results_and_ctrl_o_restores_details() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let (url, _) = scripted_provider::serve(Script {
        replies: vec![
            scripted_provider::tool_call_reply(
                "call-plan",
                "update_plan",
                r#"{"steps":[{"text":"check rows","status":"in_progress"}]}"#,
            ),
            scripted_provider::text_reply("Tool rows checked"),
        ],
        served: Arc::new(AtomicUsize::new(0)),
    });
    std::fs::create_dir_all(home.path().join("Library/Caches")).unwrap();
    let config_dir = home.path().join(".config/otto");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("config.toml"),
        binary_harness::model_config(&url, "OTTO_TEST_PROVIDER_KEY"),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_otto"));
    command
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("SHELL", "/bin/sh")
        .env("OTTO_TEST_PROVIDER_KEY", "synthetic-test-key")
        .arg("--cwd")
        .arg(workspace.path())
        .arg("--ui")
        .arg("tui");
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", tmpdir);
    }
    binary_harness::rex_title::configure(&mut command, home.path());
    let (mut master, mut child, shared) = binary_harness::job_control::spawn(command);
    wait_for_screen_text(&shared, "❯");
    master.write_all(b"set a plan\r").unwrap();
    wait_for_screen_text(&shared, "Plan updated: 0 of 1");
    wait_for_screen_text(&shared, "Tool rows checked");
    // The call ID and raw argument payload are deliberately absent in compact.
    let compact = shared.screen.lock().unwrap().dump();
    assert!(!compact.contains("call-plan"), "{compact}");
    master.write_all(b"\x0f").unwrap(); // Ctrl+O: expanded tool details.
    wait_for_screen_text(&shared, "provider: call-plan");
    master.write_all(b"/exit\r").unwrap();
    binary_harness::pty::wait_until(&shared, "TUI exit", |_| child.try_wait().unwrap().is_some());
    assert!(child.wait().unwrap().success());
}
