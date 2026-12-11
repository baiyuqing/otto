//! PTY smoke test for the terminal frontend (`--ui tui`). The test opens a
//! real PTY and spawns the built `otto` binary against the same scripted
//! loopback server the other binary tests use (see
//! `crates/otto-app/tests/binary_harness`), because there is no way to hand an external
//! integration test a fake `otto_runtime::app::Controller`.
//!
//! ## Why the screen scraper is small
//!
//! ratatui's crossterm backend, on an alternate screen, emits no scroll
//! regions (`CSI r`), insert/delete line/character (`CSI L`/`M`/`@`/`P`),
//! character repeat (`CSI b`), reverse index (`ESC M`), or OSC sequences: it
//! redraws the whole frame every tick with only cursor moves, SGR, and raw
//! text. This was confirmed by reading the exact pinned dependency sources
//! (`ratatui-crossterm-0.1.2`, `ratatui-core-0.1.2`, `crossterm-0.29.0`)
//! rather than assumed, and no `vt100`/`vte`/terminal-emulator crate is in
//! `Cargo.lock`. [`Screen`] below implements exactly the vocabulary that
//! output can contain: `CSI r;cH`/`f` (cursor position), `CSI ?25h`/`l`
//! (cursor visibility, no grid effect), `CSI ?1000`/`1002`/`1003`/`1015`/`1006h`/`l`
//! (mouse capture, no grid effect), `CSI ?2004h`/`l` (bracketed paste, no grid
//! effect), `CSI >1u`/`CSI <1u` (kitty keyboard flags push/pop, no grid
//! effect), `CSI ?1049h`/`l` (alt screen; enter resets the grid), `CSI ...m`
//! (SGR, content-inert), CR/LF, and raw UTF-8 text. Any other control sequence
//! is a bug (either in this scraper's assumptions or in the TUI emitting
//! something unexpected) and fails the test loudly rather than silently
//! mis-rendering.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

mod binary_harness;
use binary_harness::pty::{
    Screen, raw_contains, wait_for_raw_bytes, wait_for_screen_text, wait_for_screen_text_gone,
    wait_until,
};
use otto_core::config::memory::MemoryRuntime;
use otto_runtime::fixtures::scripted_provider;
use otto_runtime::memory::RememberRequest;
use otto_runtime::runtime::wiring::open_memory_service;

/// The end of the composer action hint while a turn runs (`composer_title` in
/// `crates/otto-app/src/terminal/tui/render.rs`): "Enter no action · Esc cancels
/// turn". Match it on the parsed screen only. The terminal backend writes
/// only the cells that changed, so the raw bytes of a busy frame drawn over
/// an idle one hold fragments of the text separated by cursor movements.
/// This test never queues an input, so the guidance hint does not occur here.
const BUSY_HINT: &str = "Esc cancels turn";

const STANDING_PREVIEW: &str = "Use a copper bookmark.";
const RETURNED_PREVIEW: &str = "Use an indigo bookmark.";

fn seed_recall_memories(home: &Path) {
    let runtime = MemoryRuntime {
        enabled: true,
        required: true,
        backend: "files".into(),
        dir: home.join(".otto/memory").to_str().unwrap().into(),
        ..MemoryRuntime::default()
    };
    let (service, user_scope, usable) =
        open_memory_service(&runtime, &[], &mut Vec::new()).expect("open native memory store");
    assert!(usable, "native memory store must be usable");
    // A keyed user preference is standing; a fact with the same key is an
    // ordinary lexical match. Using the same kind too would upsert one record.
    for (kind, preview) in [("preference", STANDING_PREVIEW), ("fact", RETURNED_PREVIEW)] {
        service
            .remember(&RememberRequest {
                scope: user_scope.clone(),
                kind: kind.into(),
                key: "bookmark".into(),
                text: preview.into(),
                ..RememberRequest::default()
            })
            .expect("seed native memory record");
    }
}

/// Holds the first provider response until the test releases it, then holds
/// the second stream after its first text delta until a separate release.
fn serve_with_held_second_turn(
    first_reply: &str,
    held_text: &str,
    released_text: &str,
) -> (String, Arc<AtomicUsize>, mpsc::Sender<()>, mpsc::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind provider");
    let base_url = format!("http://{}", listener.local_addr().expect("address"));
    let served = Arc::new(AtomicUsize::new(0));
    let received = Arc::clone(&served);
    let first_reply = scripted_provider::text_reply(first_reply);
    let prefix = format!(
        "data: {}\n\n",
        serde_json::json!({"choices": [{"delta": {"content": held_text}}]})
    );
    let tail = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({"choices": [{"delta": {"content": released_text}}]}),
        serde_json::json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})
    );
    let (release, gate) = mpsc::channel();
    let (allow_first, first_gate) = mpsc::channel();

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
            match received.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    if first_gate.recv().is_err() {
                        break;
                    }
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{first_reply}",
                        first_reply.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
                1 => {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                    );
                    let _ = stream.write_all(prefix.as_bytes());
                    let _ = stream.flush();
                    let _ = gate.recv();
                    let _ = stream.write_all(tail.as_bytes());
                }
                _ => {
                    let fallback =
                        scripted_provider::text_reply("unexpected extra provider request");
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{fallback}",
                        fallback.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
            }
        }
    });
    (base_url, served, release, allow_first)
}

#[test]
fn setup_wizards_display_their_questions_before_waiting_for_input() {
    for (args, dialogue) in [
        (
            &["setup"][..],
            &[
                ("Provider [", "chatgpt"),
                ("Model ID (required):", "synthetic"),
                ("[save / cancel]", "cancel"),
            ][..],
        ),
        (
            &["sandbox", "setup"][..],
            &[
                ("Allow network access?", "n"),
                ("Add GitHub CLI access?", "n"),
                ("[check / save / cancel]", "cancel"),
            ][..],
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_otto"));
        command
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", "/bin/sh")
            .current_dir(home.path())
            .args(args);
        let (mut master, mut child, output) = binary_harness::pty::spawn(command);
        for (question, answer) in dialogue {
            wait_for_raw_bytes(&output, question.as_bytes());
            writeln!(master, "{answer}").unwrap();
        }
        wait_until(&output, "wizard exit", |_| {
            child.try_wait().unwrap().is_some()
        });
        assert!(child.wait().unwrap().success());
        assert!(!home.path().join(".config/otto/config.toml").exists());
    }
}

#[test]
fn screen_handles_carriage_return_and_line_feed() {
    let mut screen = Screen::new(4, 2);

    screen.feed(b"abc\rX\nY").expect("valid terminal text");
    assert_eq!(screen.dump(), "Xbc \n Y  ");

    screen.feed(b"\x1b[?1049hnew").expect("alternate screen");
    assert_eq!(screen.dump(), "new \n    ");
}

#[test]
fn the_tui_renders_a_prompt_reply_and_restores_the_terminal_on_exit() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::Builder::new()
        .prefix("otto-pty-workspace-")
        .tempdir()
        .expect("workspace");
    // The composer prompt is the first stable visible marker that a full TUI
    // frame reached the PTY. The footer is allowed to omit or truncate fields,
    // so don't synchronize on workspace text here.
    const STARTUP_MARKER: &str = "❯";

    const PROMPT: &str = "continue the bookmark task";
    const REPLY: &str = "reply visible over the pty smoke test";
    const SECOND_PROMPT: &str = "keep the live turn running";
    const HELD_TEXT: &str = "stream held";
    const RELEASED_SUFFIX: &str = " then released";
    const RELEASED_TEXT: &str = "stream held then released";
    let (base_url, server_count, release_provider, allow_first) =
        serve_with_held_second_turn(REPLY, HELD_TEXT, RELEASED_SUFFIX);

    seed_recall_memories(home.path());

    // Seatbelt's private state directory must pre-exist even though this
    // smoke test issues no tool calls (see binary_e2e.rs for the same
    // requirement on the sandboxed-turn test).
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
    binary_harness::rex_title::configure(&mut command, home.path());
    let (mut master, mut child, shared) = binary_harness::job_control::spawn(command);

    eprintln!("[tui_pty] waiting for startup marker {STARTUP_MARKER:?}");
    wait_for_screen_text(&shared, STARTUP_MARKER);
    // Mouse reporting is on from the first frame: the alternate screen has no
    // scrollback, so a wheel notch the terminal keeps to itself does nothing.
    // `?1002` comes with it, because taking the terminal's drag away means
    // Otto has to run the text selection itself.
    wait_for_raw_bytes(&shared, b"\x1b[?1000h");
    wait_for_raw_bytes(&shared, b"\x1b[?1002h");
    wait_for_raw_bytes(&shared, b"\x1b[?2004h");
    wait_for_raw_bytes(&shared, b"\x1b[>1u");
    wait_for_raw_bytes(&shared, b"\x1b]7501;state=idle:app=otto\x1b\\");
    assert!(
        !raw_contains(&shared, b"\x1b[?1003h"),
        "any-motion reporting would wake the event loop on every pointer move"
    );
    binary_harness::job_control::suspend_resume(&mut master, &child, &shared, "local-draft");
    binary_harness::rex_title::assert_transitions(&shared, &["Otto", "previous title", "Otto"]);
    eprintln!("[tui_pty] saw startup marker; typing prompt");

    master
        .write_all(format!("{PROMPT}\r").as_bytes())
        .expect("type the prompt");
    // Observe both body previews in the same automatic chat screen, under
    // their respective headings, without typing a recall command. The first
    // provider response is still blocked even after the request reaches it.
    wait_until(
        &shared,
        "first provider request and both live recall previews",
        |shared| {
            if server_count.load(Ordering::SeqCst) != 1 {
                return false;
            }
            let screen = shared.screen.lock().unwrap().dump();
            let mut lines = screen.lines();
            lines.any(|line| line.contains("Memory recall"))
                && lines.any(|line| line.contains("Standing (1)"))
                && lines.any(|line| line.contains(STANDING_PREVIEW))
                && lines.any(|line| line.contains("Returned (1)"))
                && lines.any(|line| line.contains(RETURNED_PREVIEW))
                && !screen.contains(REPLY)
        },
    );
    allow_first
        .send(())
        .expect("release provider after seeing both recall previews");
    eprintln!("[tui_pty] waiting for reply {REPLY:?}");
    wait_for_screen_text(&shared, REPLY);
    wait_for_raw_bytes(&shared, b"\x1b]7501;state=working:app=otto\x1b\\");
    wait_for_raw_bytes(&shared, b"\x1b]7501;state=done:app=otto\x1b\\");
    eprintln!("[tui_pty] saw reply; waiting for the turn to finish (busy title to clear)");
    // The reply text lands on screen mid-turn (the streaming sink redraws on
    // every event), while the composer still shows the busy hint. Enter
    // during a turn queues the line (`App::handle_busy_composer_key`) and
    // runs it after the turn, so `/exit` typed now would take the queued
    // path instead of the idle one this test covers. The `working` and
    // `done` records above are written whole, not as changed cells, and
    // `finish_turn` clears the busy state before it queues `done`; the
    // screen wait then covers the frame that replaces the busy hint.
    wait_for_screen_text_gone(&shared, BUSY_HINT);
    wait_until(
        &shared,
        "completed turn retains both recall previews",
        |shared| {
            let screen = shared.screen.lock().unwrap().dump();
            screen.contains(REPLY)
                && screen.contains(STANDING_PREVIEW)
                && screen.contains(RETURNED_PREVIEW)
        },
    );
    eprintln!("[tui_pty] turn finished");
    // The composer was cleared on Enter, so the only thing that can still
    // put the prompt on screen is the transcript entry the submission
    // echoed into it.
    let screen = shared.screen.lock().unwrap().dump();
    assert!(
        screen.contains(&format!("❯ {PROMPT}")),
        "the submitted prompt is missing from the transcript:\n{screen}"
    );
    assert!(
        server_count.load(Ordering::SeqCst) >= 1,
        "the loopback server was never called"
    );

    assert_local_input_identity(home.path(), PROMPT);
    master
        .write_all(b"/inputs\r")
        .expect("list local input recovery");
    wait_for_screen_text(&shared, "Inputs for session");
    wait_for_screen_text(&shared, "Tui / Direct / delivered");

    master
        .write_all(b"/memory workspace\r")
        .expect("inspect the project inventory");
    wait_for_screen_text(&shared, "Project memory");
    master.write_all(b"v").expect("inspect the last request");
    wait_for_screen_text(&shared, "Most recent sent request");
    wait_for_screen_text(&shared, "[q] Reveal");
    master.write_all(b"q").expect("reveal the recall query");
    wait_for_screen_text(&shared, "Recall query");
    wait_for_screen_text(&shared, PROMPT);
    master.write_all(b"\x1b").expect("fold the query");
    wait_for_screen_text_gone(&shared, "Recall query");
    master.write_all(b"\x1b").expect("close the inspector");
    wait_for_screen_text_gone(&shared, "Most recent sent request");
    assert_eq!(
        server_count.load(Ordering::SeqCst),
        1,
        "read-only inspector sent a model request"
    );

    master.write_all(b"/rename\r").expect("open rename form");
    wait_for_screen_text(&shared, "Rename session");
    master
        .write_all("中文会话".as_bytes())
        .expect("type the original Unicode name");
    master
        .write_all(b"\x1b[D\x7f")
        .expect("move left and delete one Unicode character");
    master
        .write_all("对\r".as_bytes())
        .expect("finish the Unicode name and submit");
    wait_for_screen_text(&shared, "Session name: 中文对话");

    master
        .write_all(b"/session\r")
        .expect("open session details");
    wait_for_screen_text(&shared, "Workspace:");
    wait_for_screen_text(&shared, "中文对话");
    master.write_all(b"\x1b").expect("return to the composer");
    wait_for_screen_text_gone(&shared, "Workspace:");

    master
        .write_all(format!("{SECOND_PROMPT}\r").as_bytes())
        .expect("start the held turn");
    wait_for_screen_text(&shared, HELD_TEXT);
    binary_harness::job_control::suspend_resume(&mut master, &child, &shared, "live-draft");
    // The held turn stays busy, so the hint remains on screen after the
    // redraw that follows the resume.
    wait_for_screen_text(&shared, BUSY_HINT);
    master
        .write_all(b"/context\r")
        .expect("open context while busy");
    wait_for_screen_text(&shared, "Context");
    master
        .write_all(b"\x1b")
        .expect("return from context without canceling the turn");
    wait_for_screen_text_gone(&shared, "Context");
    wait_until(&shared, "the busy composer to remain visible", |shared| {
        shared.screen.lock().unwrap().contains(BUSY_HINT)
    });
    assert_eq!(
        server_count.load(Ordering::SeqCst),
        2,
        "closing context must not cancel or restart the live turn"
    );

    // A centered feature panel never covers the composer. Closing it therefore
    // need not redraw an unchanged busy title; assert the current screen state
    // above instead of requiring a duplicate title in the raw terminal bytes.
    release_provider
        .send(())
        .expect("release the provider after returning to the composer");
    wait_for_screen_text(&shared, RELEASED_TEXT);
    wait_for_screen_text_gone(&shared, BUSY_HINT);
    assert_eq!(
        server_count.load(Ordering::SeqCst),
        2,
        "the live turn should reach the provider exactly once"
    );

    master.write_all(b"/exit\r").expect("type /exit");
    eprintln!("[tui_pty] typed /exit; waiting for child to exit");
    let status = child.wait().expect("wait for the child to exit");
    eprintln!("[tui_pty] child exited: {status:?}");
    assert!(status.success(), "otto --ui tui exited with {status:?}");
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

    // A clean terminal restore leaves the alternate screen and disables the
    // mouse reporting enabled at startup.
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
    wait_for_raw_bytes(&shared, b"\x1b[?1000l");
    wait_for_raw_bytes(&shared, b"\x1b[?2004l");
    wait_for_raw_bytes(&shared, b"\x1b[<1u");
    eprintln!("[tui_pty] saw alt-screen exit sequence");
}

/// A child spawned on the harness PTY must not inherit the master descriptor.
/// If it did, the master would stay open after the test process exits, the
/// session would never get SIGHUP, and the shell and Otto would keep running.
#[test]
fn a_pty_child_does_not_inherit_the_master_descriptor() {
    use std::os::fd::AsRawFd as _;
    let mut probe = Command::new("/bin/sh");
    probe.args([
        "-c",
        "read master_fd; if { true >&\"$master_fd\"; } 2>/dev/null; then echo MASTER-INHERITED; else echo MASTER-CLOSED; fi",
    ]);
    let (mut master, mut child, shared) = binary_harness::pty::spawn(probe);
    // The child sees inherited descriptors under the parent's numbers.
    master
        .write_all(format!("{}\n", master.as_raw_fd()).as_bytes())
        .expect("send the master descriptor number");
    wait_until(&shared, "descriptor probe result", |shared| {
        raw_contains(shared, b"MASTER-CLOSED") || raw_contains(shared, b"MASTER-INHERITED")
    });
    let _ = child.wait();
    assert!(
        raw_contains(&shared, b"MASTER-CLOSED"),
        "the child inherited the PTY master descriptor"
    );
}

/// Inspect only the test-owned home, never a developer's real session tree.
fn assert_local_input_identity(home: &std::path::Path, prompt: &str) {
    fn collect(directory: &std::path::Path, records: &mut Vec<serde_json::Value>) {
        for entry in std::fs::read_dir(directory).expect("test session directory") {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, records);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            {
                for line in std::fs::read_to_string(path).unwrap().lines() {
                    if let Ok(record) = serde_json::from_str(line) {
                        records.push(record);
                    }
                }
            }
        }
    }
    let mut records = Vec::new();
    collect(home, &mut records);
    let intent = records
        .iter()
        .find(|record| {
            record.get("customType").and_then(|value| value.as_str())
                == Some("otto.input_submissions")
                && record["data"]["text"] == prompt
        })
        .expect("PTY Enter persisted recoverable intent");
    let input_id = intent["data"]["id"].as_str().expect("stable input ID");
    assert_eq!(intent["data"]["provenance"]["source"], "tui");
    assert_eq!(intent["data"]["provenance"]["delivery"], "direct");
    assert!(
        records
            .iter()
            .any(|record| record["message"]["details"]["otto"]["inputId"] == input_id),
        "PTY Enter must deliver the same stable input ID"
    );
}
