//! PTY test for an input queued while a turn runs: it is pinned above the
//! composer, and it is appended to the transcript when the next turn
//! delivers it, between the first turn's output and the second turn's reply.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

mod binary_harness;
use binary_harness::pty::{wait_for_screen_text, wait_for_screen_text_gone, wait_until};
use otto_application::fixtures::scripted_provider;

const PROMPT_ONE: &str = "first prompt text";
const QUEUED_TEXT: &str = "queued follow up question";
const HELD_TEXT: &str = "stream held";
const RELEASED_SUFFIX: &str = " then released";
const RELEASED_TEXT: &str = "stream held then released";
const SECOND_REPLY: &str = "second reply done";

/// Holds the first provider stream after its first text delta until the test
/// releases it; the second request gets a complete reply at once.
fn serve_with_held_first_turn() -> (String, Arc<AtomicUsize>, mpsc::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind provider");
    let base_url = format!("http://{}", listener.local_addr().expect("address"));
    let served = Arc::new(AtomicUsize::new(0));
    let received = Arc::clone(&served);
    let second_reply = scripted_provider::text_reply(SECOND_REPLY);
    let prefix = format!(
        "data: {}\n\n",
        serde_json::json!({"choices": [{"delta": {"content": HELD_TEXT}}]})
    );
    let tail = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({"choices": [{"delta": {"content": RELEASED_SUFFIX}}]}),
        serde_json::json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})
    );
    let (release, gate) = mpsc::channel();
    thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else { continue };
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            let header_end = loop {
                if let Some(index) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    break index + 4;
                }
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break 0,
                    Ok(read) => request.extend_from_slice(&buffer[..read]),
                }
            };
            if header_end == 0 {
                continue;
            }
            let head = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let mut body = request[header_end..].to_vec();
            while body.len() < length {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => body.extend_from_slice(&buffer[..read]),
                }
            }
            if received.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                );
                let _ = stream.write_all(prefix.as_bytes());
                let _ = stream.flush();
                let _ = gate.recv();
                let _ = stream.write_all(tail.as_bytes());
            } else {
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{second_reply}",
                    second_reply.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        }
    });
    (base_url, served, release)
}

fn rows(shared: &binary_harness::pty::Shared) -> Vec<String> {
    shared
        .screen
        .lock()
        .unwrap()
        .dump()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn row_of(rows: &[String], needle: &str) -> usize {
    rows.iter()
        .position(|row| row.contains(needle))
        .unwrap_or_else(|| panic!("{needle:?} not on screen:\n{}", rows.join("\n")))
}

fn count_of(rows: &[String], needle: &str) -> usize {
    rows.iter().filter(|row| row.contains(needle)).count()
}

#[test]
fn a_queued_input_is_pinned_then_appended_to_the_transcript_on_delivery() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::Builder::new()
        .prefix("otto-pty-workspace-")
        .tempdir()
        .expect("workspace");
    let (base_url, served, release_provider) = serve_with_held_first_turn();
    std::fs::create_dir_all(home.path().join("Library/Caches")).expect("cache base");
    let config_dir = home.path().join(".config/otto");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::write(
        config_dir.join("config.toml"),
        binary_harness::model_config(&base_url, "OTTO_API_KEY"),
    )
    .expect("write config");

    let mut command = Command::new(env!("CARGO_BIN_EXE_otto"));
    command
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("SHELL", "/bin/sh")
        .env("OTTO_API_KEY", "sk-e2e-not-a-real-key")
        .arg("--cwd")
        .arg(workspace.path())
        .arg("--ui")
        .arg("tui");
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        command.env("TMPDIR", tmpdir);
    }
    let (mut master, mut child, shared) = binary_harness::pty::spawn(command);

    wait_for_screen_text(&shared, "❯");
    master
        .write_all(format!("{PROMPT_ONE}\r").as_bytes())
        .expect("type the first prompt");
    wait_for_screen_text(&shared, HELD_TEXT);

    // Queued while the turn is busy: pinned above the composer, once.
    master
        .write_all(format!("/queue {QUEUED_TEXT}\r").as_bytes())
        .expect("type the queued input");
    wait_for_screen_text(&shared, "Queued 1 · Ctrl+U withdraw next");
    let screen = rows(&shared);
    let held = row_of(&screen, HELD_TEXT);
    let header = row_of(&screen, "Queued 1 · Ctrl+U withdraw next");
    let queued = row_of(&screen, QUEUED_TEXT);
    let title = row_of(&screen, "Esc cancels turn");
    assert_eq!(count_of(&screen, QUEUED_TEXT), 1, "{}", screen.join("\n"));
    assert!(held < header && header < queued, "{}", screen.join("\n"));
    assert_eq!(
        queued + 1,
        title,
        "the queued row is directly above the composer:\n{}",
        screen.join("\n")
    );

    release_provider.send(()).expect("release the held stream");
    wait_for_screen_text(&shared, SECOND_REPLY);
    wait_for_screen_text_gone(&shared, "Esc cancels turn");
    wait_until(&shared, "the pinned rows to leave", |shared| {
        let screen = rows(shared);
        count_of(&screen, "Queued 1") == 0
            && count_of(&screen, "sending ·") == 0
            && count_of(&screen, "uncertain ·") == 0
    });
    let screen = rows(&shared);
    let released = row_of(&screen, RELEASED_TEXT);
    let queued = row_of(&screen, QUEUED_TEXT);
    let reply = row_of(&screen, SECOND_REPLY);
    assert_eq!(count_of(&screen, QUEUED_TEXT), 1, "{}", screen.join("\n"));
    assert!(
        released < queued && queued < reply,
        "the delivered input sits between the first output and the reply:\n{}",
        screen.join("\n")
    );
    assert_eq!(served.load(Ordering::SeqCst), 2);

    master.write_all(b"/inputs\r").expect("list inputs");
    wait_for_screen_text(&shared, "Inputs for session");
    wait_for_screen_text(&shared, "/ delivered");

    master.write_all(b"/exit\r").expect("type /exit");
    let status = child.wait().expect("wait for the child to exit");
    assert!(status.success(), "otto --ui tui exited with {status:?}");
}
