//! What the `otto` binary does with real process state: the terminal check
//! on its standard streams, SIGINT, and the log written to stderr. No test
//! here needs a provider or the network.

#![cfg(unix)]
#![allow(unsafe_code)]

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn otto(home: &Path, workspace: &Path, args: &[&str]) -> Command {
    let config = home.join(".config/otto");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::write(
        config.join("config.toml"),
        r#"
default_model = "alpha/gpt-test"

[providers.alpha]
type = "openai-compatible"
base_url = "https://api.openai.com/v1"
api_key_env = "ALPHA_KEY"
models."gpt-test" = {}

[mcp]
enabled = false

[memory]
enabled = false

[sandbox]
driver = "off"
"#,
    )
    .expect("write config");
    let mut command = Command::new(env!("CARGO_BIN_EXE_otto"));
    command
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("SHELL", "/bin/sh")
        .env("ALPHA_KEY", "synthetic-key")
        .env("OTTO_STARTUP_TRACE", "1")
        .args(args)
        .arg("--cwd")
        .arg(workspace);
    command
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_terminal_on_stdin_alone_is_not_an_interactive_terminal() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let pty = nix::pty::openpty(None, None).expect("open a pty");
    let output = otto(home.path(), workspace.path(), &["--attach"])
        .stdin(Stdio::from(pty.slave))
        .output()
        .expect("run otto");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("--attach requires terminal stdin and stdout"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn sigint_in_the_repl_exits_130() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let mut child = otto(home.path(), workspace.path(), &["--ui", "repl"])
        // Stays open, so the REPL waits for input until the signal arrives.
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn otto");
    let mut reader = BufReader::new(child.stderr.take().expect("stderr"));
    let mut log = String::new();
    while !log.contains("startup ready:") {
        let read = reader.read_line(&mut log).expect("read stderr");
        assert_ne!(read, 0, "otto exited before it was ready: {log}");
    }
    // SAFETY: `child.id()` is this test's own `otto` process, not yet waited for.
    let sent = unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    assert_eq!(sent, 0, "send SIGINT");
    let _ = reader.read_to_string(&mut log);
    let status = child.wait().expect("wait");
    assert_eq!(status.code(), Some(130), "{status:?}: {log}");
}

/// The retention scan refuses a session root that is a symbolic link and logs
/// a warning, which ACP writes to stderr.
#[test]
fn acp_writes_its_log_to_stderr() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    std::fs::create_dir(home.path().join(".otto")).expect("state directory");
    std::os::unix::fs::symlink(sessions.path(), home.path().join(".otto/sessions"))
        .expect("symlink");
    let output = otto(home.path(), workspace.path(), &["acp"])
        .stdin(Stdio::null())
        .output()
        .expect("run otto");
    assert!(
        stderr(&output).contains("session retention scan failed"),
        "{:?}: {}",
        output.status,
        stderr(&output)
    );
}
