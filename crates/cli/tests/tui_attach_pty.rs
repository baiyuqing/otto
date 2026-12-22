//! PTY test for `otto --attach`: the TUI as a client of a running
//! `otto serve`.

#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

mod binary_harness;
use binary_harness::pty::{
    CONTEXT_PANEL_HEADER, raw_contains, wait_for_raw_bytes, wait_for_screen_text,
    wait_for_screen_text_gone, wait_until,
};
use otto_assembly::fixtures::scripted_provider::{Script, serve, text_reply};

fn otto(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_otto"));
    command
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("SHELL", "/bin/sh")
        .env("OTTO_API_KEY", "sk-e2e-not-a-real-key");
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", tmpdir);
    }
    command
}

const DISCONNECTED: &str = "disconnected from otto serve";
/// The end of the composer action hint while a turn runs. Match it on the
/// parsed screen only: the terminal backend writes only the cells that
/// changed, so the raw bytes of a busy frame drawn over an idle one hold
/// fragments of the text separated by cursor movements.
const BUSY_HINT: &str = "Esc cancels turn";
const STATUS_WORKING: &[u8] = b"\x1b]7501;state=working:app=otto\x1b\\";
const STATUS_DONE: &[u8] = b"\x1b]7501;state=done:app=otto\x1b\\";

fn healthy(socket: &Path) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return false;
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let request = "GET /healthz HTTP/1.1\r\nHost: otto\r\nConnection: close\r\n\r\n";
    let mut reply = String::new();
    stream.write_all(request.as_bytes()).is_ok()
        && stream.read_to_string(&mut reply).is_ok()
        && reply.starts_with("HTTP/1.1 200")
}

struct Serve(Child);

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_serve(home: &Path, workspace: &Path, socket: &Path) -> Serve {
    let server = Serve(
        otto(home)
            .args(["serve", "--cwd"])
            .arg(workspace)
            .args(["--sandbox", "off", "--socket"])
            .arg(socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn otto serve"),
    );
    let start = Instant::now();
    while !healthy(socket) {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "otto serve did not start"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    server
}

/// One HTTP/1.1 request over the socket; returns the body once serve closes
/// the connection.
fn http(socket: &Path, method: &str, path: &str, body: &str) -> String {
    let mut stream = UnixStream::connect(socket).expect("connect to serve");
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: otto\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).expect("read the reply");
    reply
        .split_once("\r\n\r\n")
        .map_or("", |(_, body)| body)
        .to_string()
}

#[test]
fn attach_renders_a_served_turn_rejects_local_commands_and_restores_the_terminal() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let socket_dir = tempfile::tempdir().expect("socket dir");
    std::fs::set_permissions(socket_dir.path(), std::fs::Permissions::from_mode(0o700))
        .expect("chmod socket dir");
    let socket = socket_dir.path().join("o.sock");

    const PROMPT: &str = "send the attached prompt";
    const REPLY: &str = "reply visible over the attach pty";
    const OTHER_PROMPT: &str = "prompt from another client";
    const OTHER_REPLY: &str = "reply to the other client";
    const UNICODE_PROMPT: &str = "中文对话";
    const UNICODE_REPLY: &str = "reply to the Unicode prompt";
    let served = Arc::new(AtomicUsize::new(0));
    let (base_url, requests) = serve(Script {
        replies: vec![
            text_reply(REPLY),
            text_reply(OTHER_REPLY),
            text_reply(UNICODE_REPLY),
        ],
        served: Arc::clone(&served),
    });
    std::fs::create_dir_all(home.path().join("Library/Caches")).expect("cache base");
    let config_dir = home.path().join(".config/otto");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::write(
        config_dir.join("config.toml"),
        binary_harness::model_config(&base_url, "OTTO_API_KEY"),
    )
    .expect("write config");

    let mut server = start_serve(home.path(), workspace.path(), &socket);

    let client_config = home.path().join("observer-client.toml");
    std::fs::write(&client_config, "[ui.observer]\ntoggle = \"F8\"\n")
        .expect("client-local observer configuration");
    let mut attach = otto(home.path());
    attach
        .arg("--config")
        .arg(&client_config)
        .args(["--attach", "--socket"])
        .arg(&socket)
        .arg("--cwd")
        .arg(workspace.path());
    binary_harness::rex_title::configure(&mut attach, home.path());
    let (mut master, mut child, shared) = binary_harness::job_control::spawn(attach);
    wait_for_raw_bytes(&shared, b"\x1b]7501;state=idle:app=otto\x1b\\");

    wait_for_screen_text(&shared, "❯");
    wait_for_raw_bytes(&shared, b"\x1b[?1049h");
    wait_for_raw_bytes(&shared, b"\x1b[>1u");

    master
        .write_all(b"attach-draft")
        .expect("type client draft");
    wait_for_screen_text(&shared, "attach-draft");
    master
        .write_all(b"\x1b[19~")
        .expect("configured F8 observer key");
    wait_for_screen_text(&shared, "No sub-agents");
    binary_harness::job_control::cycle(&mut master, &child, &shared, "No sub-agents");
    wait_for_screen_text_gone(&shared, "attach-draft");
    master
        .write_all(b"\x1b[19~")
        .expect("return to attached composer");
    wait_for_screen_text(&shared, "attach-draft");
    master.write_all(b"\x15").expect("clear test draft");
    binary_harness::job_control::suspend_resume(&mut master, &child, &shared, "attached-unsent");
    binary_harness::rex_title::assert_transitions(
        &shared,
        &["Otto", "previous title", "Otto", "shell title", "Otto"],
    );

    // No local echo: the `user_message` frame from serve puts the prompt on
    // screen, followed by the streamed reply.
    master
        .write_all(format!("{PROMPT}\r").as_bytes())
        .expect("type the prompt");
    wait_for_screen_text(&shared, &format!("❯ {PROMPT}"));
    wait_for_screen_text(&shared, REPLY);
    // Status records are written whole, and `done` is queued after the busy
    // state is cleared, so the screen wait covers the frame that replaces
    // the busy hint.
    wait_for_raw_bytes(&shared, STATUS_WORKING);
    wait_for_raw_bytes(&shared, STATUS_DONE);
    wait_for_screen_text_gone(&shared, BUSY_HINT);

    master.write_all(b"/login\r").expect("type /login");
    wait_for_screen_text(&shared, "/login: not available with --attach");

    // A turn another client starts over the socket appears with its prompt
    // and its reply.
    let listed = http(
        &socket,
        "GET",
        &format!(
            "/v1/sessions?workspace={}",
            workspace.path().canonicalize().unwrap().display()
        ),
        "",
    );
    let listed: serde_json::Value = serde_json::from_str(&listed).expect("session list");
    let session = listed["sessions"][0]["id"]
        .as_str()
        .expect("session id")
        .to_string();
    let remote_turn_raw_before = shared.raw.lock().unwrap().len();
    http(
        &socket,
        "POST",
        &format!("/v1/sessions/{session}/turns"),
        &format!("{{\"text\":\"{OTHER_PROMPT}\",\"queue\":true}}"),
    );
    wait_for_screen_text(&shared, &format!("❯ {OTHER_PROMPT}"));
    wait_for_screen_text(&shared, OTHER_REPLY);
    for (what, record) in [
        ("the remote turn's working status", STATUS_WORKING),
        ("the remote turn's done status", STATUS_DONE),
    ] {
        wait_until(&shared, what, |shared| {
            shared.raw.lock().unwrap()[remote_turn_raw_before..]
                .windows(record.len())
                .any(|window| window == record)
        });
    }
    wait_for_screen_text_gone(&shared, BUSY_HINT);

    master
        .write_all(b"/context\r")
        .expect("open remote context");
    wait_for_screen_text(&shared, CONTEXT_PANEL_HEADER);
    master
        .write_all(b"\x1b")
        .expect("return to attached composer");
    wait_for_screen_text_gone(&shared, CONTEXT_PANEL_HEADER);

    master
        .write_all("中文会话\x1b[D\x7f对\r".as_bytes())
        .expect("edit and submit a Unicode prompt");
    wait_for_screen_text(&shared, &format!("❯ {UNICODE_PROMPT}"));
    wait_for_screen_text(&shared, UNICODE_REPLY);
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .any(|body| body.contains(UNICODE_PROMPT)),
        "the provider never received the edited Unicode prompt"
    );

    // With serve gone the prompt is refused and the loop keeps retrying; the
    // session is resumed when serve returns on the same socket.
    drop(server);
    wait_for_screen_text(&shared, DISCONNECTED);
    master
        .write_all(b"refused prompt\r")
        .expect("type a prompt");
    wait_until(&shared, "the prompt to be refused", |shared| {
        shared
            .screen
            .lock()
            .unwrap()
            .dump()
            .matches(DISCONNECTED)
            .count()
            >= 2
    });
    server = start_serve(home.path(), workspace.path(), &socket);
    wait_for_screen_text(&shared, "reconnected to otto serve");

    master.write_all(b"/exit\r").expect("type /exit");
    let status = child.wait().expect("wait for otto --attach");
    assert!(status.success(), "otto --attach exited with {status:?}");
    binary_harness::rex_title::assert_transitions(
        &shared,
        &[
            "Otto",
            "previous title",
            "Otto",
            "shell title",
            "Otto",
            "shell title",
        ],
    );
    wait_for_raw_bytes(&shared, b"\x1b[?1049l");
    wait_for_raw_bytes(&shared, b"\x1b[?1002l");
    {
        let raw = shared.raw.lock().unwrap();
        let prefix = b"\x1b]7501;";
        let start = raw
            .windows(prefix.len())
            .rposition(|bytes| bytes == prefix)
            .expect("program status record");
        assert!(
            raw[start..].starts_with(b"\x1b]7501;state=done:app=otto\x1b\\"),
            "completion must survive terminal restoration"
        );
    }
    assert!(raw_contains(&shared, b"\x1b[?2004l"));
    assert!(raw_contains(&shared, b"\x1b[<1u"));
    drop(server);
}

#[test]
fn attach_with_resume_opens_the_named_session() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::tempdir().expect("workspace");
    let socket_dir = tempfile::tempdir().expect("socket dir");
    std::fs::set_permissions(socket_dir.path(), std::fs::Permissions::from_mode(0o700))
        .expect("chmod socket dir");
    let socket = socket_dir.path().join("o.sock");
    const REPLY: &str = "reply stored before the attach";
    let (base_url, _requests) = serve(Script {
        replies: vec![text_reply(REPLY)],
        served: Arc::new(AtomicUsize::new(0)),
    });
    std::fs::create_dir_all(home.path().join("Library/Caches")).expect("cache base");
    let config_dir = home.path().join(".config/otto");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::write(
        config_dir.join("config.toml"),
        binary_harness::model_config(&base_url, "OTTO_API_KEY"),
    )
    .expect("write config");
    let _server = start_serve(home.path(), workspace.path(), &socket);
    let created: serde_json::Value =
        serde_json::from_str(&http(&socket, "POST", "/v1/sessions", "{}")).expect("session");
    let session = created["id"].as_str().expect("session id");
    let turn = http(
        &socket,
        "POST",
        &format!("/v1/sessions/{session}/turns"),
        r#"{"text":"stored prompt","stream":false}"#,
    );
    assert!(turn.contains(REPLY), "{turn}");

    let mut attach = otto(home.path());
    attach
        .args(["--attach", "--resume", session, "--socket"])
        .arg(&socket)
        .arg("--cwd")
        .arg(workspace.path());
    let (_master, mut child, shared) = binary_harness::pty::spawn(attach);
    wait_for_screen_text(&shared, REPLY);
    child.kill().expect("stop the attached client");
    child.wait().expect("wait for the attached client");
}
