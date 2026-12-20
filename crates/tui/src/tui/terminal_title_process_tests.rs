//! Title save and restore, observed through a child copy of this test binary.
//!
//! The title state is process-wide and `set_title` writes to the process's
//! stdout. Each scenario therefore runs alone in a child process whose
//! stdout is a pipe read by the parent test, never the developer's terminal.
//! The child gets a `PATH` that holds only a fixture `rex` script and a
//! fixed `REX_BLOCK`, so no real Rex client is started. The parent asserts
//! on the exact OSC 2 sequences the child wrote; the child asserts on the
//! title state after each step.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::*;

/// Set in the child process; the scenario body runs only there.
const CHILD: &str = "OTTO_TUI_TERMINAL_TITLE_CHILD";
const BLOCK: &str = "block:fixture";
const PREVIOUS: &str = "Shell title";

fn in_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

fn state() -> String {
    match &*TITLE.lock().expect("title lock") {
        TitleState::Inactive => "inactive".into(),
        TitleState::Abandoned => "abandoned".into(),
        TitleState::Released => "released".into(),
        TitleState::ForegroundWithoutOverride => "foreground".into(),
        TitleState::ForegroundWithOverride { previous } => {
            format!("foreground, restore {previous:?}")
        }
    }
}

fn set_state(state: TitleState) {
    *TITLE.lock().expect("title lock") = state;
}

/// A directory holding a `rex` script that records its arguments, prints
/// `reply` and exits with `status`.
struct Rex {
    dir: tempfile::TempDir,
}

impl Rex {
    fn new(reply: &[u8], status: i32) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("rex dir");
        let base = dir.path().display();
        std::fs::write(dir.path().join("reply"), reply).expect("reply");
        let script = dir.path().join("rex");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{base}/args'\n/bin/cat '{base}/reply'\nexit {status}\n"
            ),
        )
        .expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        Self { dir }
    }

    fn reply(title: &str, status: i32) -> Self {
        Self::new(format!("{{\"title\":\"{title}\"}}").as_bytes(), status)
    }

    fn path(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    /// The arguments of the last run, one per line; `None` if it never ran.
    fn args(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join("args")).ok()
    }
}

/// Runs the test `name` of this module alone in a child process with
/// `path` as its `PATH` and `block` as its `REX_BLOCK`, and returns the
/// titles of the OSC 2 sequences it wrote to stdout, in order.
fn run_child(name: &str, path: &Path, block: Option<&str>) -> Vec<String> {
    let module = module_path!().split_once("::").expect("crate prefix").1;
    let test = format!("{module}::{name}");
    let mut command = Command::new(std::env::current_exe().expect("test binary"));
    command
        .args([test.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .env("PATH", path)
        .env_remove("REX_BLOCK")
        .stdin(Stdio::null());
    if let Some(block) = block {
        command.env("REX_BLOCK", block);
    }
    let output = command.output().expect("run child test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "child {test} failed\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let titles = osc2_titles(&output.stdout);
    // Nothing but these sequences may carry an escape byte.
    let escapes = output.stdout.iter().filter(|&&byte| byte == 0x1b).count();
    assert_eq!(escapes, 2 * titles.len(), "{stdout:?}");
    titles
}

/// The titles of every `ESC ] 2 ; <title> ESC \` in `bytes`.
fn osc2_titles(bytes: &[u8]) -> Vec<String> {
    let find = |haystack: &[u8], needle: &[u8]| {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    };
    let mut titles = Vec::new();
    let mut rest = bytes;
    while let Some(start) = find(rest, b"\x1b]2;") {
        let after = &rest[start + 4..];
        let end = find(after, b"\x1b\\").expect("terminated OSC 2");
        titles.push(String::from_utf8(after[..end].to_vec()).expect("UTF-8 title"));
        rest = &after[end + 2..];
    }
    titles
}

/// A JSON reply of exactly `QUERY_LIMIT` bytes and the title it holds.
fn reply_at_limit() -> (String, String) {
    let title = "a".repeat(QUERY_LIMIT - r#"{"title":""}"#.len());
    let reply = format!("{{\"title\":\"{title}\"}}");
    assert_eq!(reply.len(), QUERY_LIMIT);
    (reply, title)
}

/// Taking the foreground saves the Rex title and sets `Otto`; giving it up
/// (a suspend) restores the saved title. Rex is asked with the documented
/// arguments.
#[tokio::test]
async fn the_foreground_saves_the_title_sets_otto_and_restores_on_release() {
    if in_child() {
        set_state(TitleState::Released);
        acquire_foreground().await;
        assert_eq!(state(), format!("foreground, restore {PREVIOUS:?}"));
        release_foreground();
        assert_eq!(state(), "released");
        return;
    }
    let rex = Rex::reply(PREVIOUS, 0);
    let titles = run_child(
        "the_foreground_saves_the_title_sets_otto_and_restores_on_release",
        &rex.path(),
        Some(BLOCK),
    );
    assert_eq!(titles, ["Otto", PREVIOUS]);
    assert_eq!(
        rex.args().as_deref(),
        Some("--autostart=false\n--timeout=500ms\nblock\ncall\n-b\nblock:fixture\ntitle\n{}\n")
    );
}

/// Dropping the guard at exit restores the title of the foreground period.
#[tokio::test]
async fn dropping_the_guard_restores_the_saved_title() {
    if in_child() {
        set_state(TitleState::Released);
        let guard = TerminalTitle(());
        acquire_foreground().await;
        drop(guard);
        assert_eq!(state(), "inactive");
        return;
    }
    let rex = Rex::reply(PREVIOUS, 0);
    let titles = run_child(
        "dropping_the_guard_restores_the_saved_title",
        &rex.path(),
        Some(BLOCK),
    );
    assert_eq!(titles, ["Otto", PREVIOUS]);
}

/// The panic hook restores the saved title once; neither a second call nor
/// the guard dropped during unwinding writes it again. Without a session
/// it changes nothing.
#[tokio::test]
async fn a_panic_restores_the_title_once() {
    if in_child() {
        restore_after_panic();
        assert_eq!(state(), "inactive");
        set_state(TitleState::ForegroundWithOverride {
            previous: PREVIOUS.into(),
        });
        let guard = TerminalTitle(());
        restore_after_panic();
        assert_eq!(state(), "abandoned");
        restore_after_panic();
        release_foreground();
        assert_eq!(state(), "abandoned");
        drop(guard);
        assert_eq!(state(), "inactive");
        return;
    }
    let empty = tempfile::tempdir().expect("empty PATH");
    let titles = run_child("a_panic_restores_the_title_once", empty.path(), None);
    assert_eq!(titles, [PREVIOUS]);
}

/// Rex exiting with an error leaves the title alone, even when it printed a
/// title; giving up the foreground then writes nothing either.
#[tokio::test]
async fn a_failed_title_query_leaves_the_title_alone() {
    if in_child() {
        set_state(TitleState::Released);
        acquire_foreground().await;
        assert_eq!(state(), "foreground");
        release_foreground();
        assert_eq!(state(), "released");
        return;
    }
    let rex = Rex::reply(PREVIOUS, 1);
    let titles = run_child(
        "a_failed_title_query_leaves_the_title_alone",
        &rex.path(),
        Some(BLOCK),
    );
    assert_eq!(titles, Vec::<String>::new());
    assert!(rex.args().is_some(), "rex was not asked");
}

#[tokio::test]
async fn a_reply_of_exactly_the_size_limit_is_used() {
    let (reply, title) = reply_at_limit();
    if in_child() {
        set_state(TitleState::Released);
        acquire_foreground().await;
        assert_eq!(state(), format!("foreground, restore {title:?}"));
        return;
    }
    let rex = Rex::new(reply.as_bytes(), 0);
    let titles = run_child(
        "a_reply_of_exactly_the_size_limit_is_used",
        &rex.path(),
        Some(BLOCK),
    );
    assert_eq!(titles, ["Otto"]);
}

/// One byte over the limit is refused even though the first `QUERY_LIMIT`
/// bytes, and the whole reply, are valid JSON.
#[tokio::test]
async fn a_reply_over_the_size_limit_is_ignored() {
    if in_child() {
        set_state(TitleState::Released);
        acquire_foreground().await;
        assert_eq!(state(), "foreground");
        return;
    }
    let (reply, _) = reply_at_limit();
    let rex = Rex::new(format!("{reply}\n").as_bytes(), 0);
    let titles = run_child(
        "a_reply_over_the_size_limit_is_ignored",
        &rex.path(),
        Some(BLOCK),
    );
    assert_eq!(titles, Vec::<String>::new());
}

/// Rex is asked only for a full block ID in `REX_BLOCK`.
#[tokio::test]
async fn rex_is_not_asked_without_a_block_id() {
    if in_child() {
        set_state(TitleState::Released);
        acquire_foreground().await;
        assert_eq!(state(), "foreground");
        return;
    }
    for block in [None, Some("pane:1")] {
        let rex = Rex::reply(PREVIOUS, 0);
        let titles = run_child("rex_is_not_asked_without_a_block_id", &rex.path(), block);
        assert_eq!(titles, Vec::<String>::new(), "{block:?}");
        assert_eq!(rex.args(), None, "{block:?}");
    }
}
