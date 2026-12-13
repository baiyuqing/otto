//! PTY test that the full-screen TUI renders the markdown of an assistant
//! reply: emphasis and inline code delimiters are consumed by the renderer
//! and do not reach the screen as literal characters. A heading shows without
//! its `#` markers, and `**` next to CJK punctuation renders bold.

use std::io::Write as _;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

mod binary_harness;
use binary_harness::pty::{wait_for_screen_text, wait_for_screen_text_gone};
use otto_assembly::fixtures::scripted_provider;

const REPLY: &str = "# Heading text\n\nA paragraph with **bold word** and `code span` here.\n\n- first item\n- second item\n\n**粗体中文**\n\n**结论：**这是正文\n";

#[test]
fn the_tui_renders_markdown_in_an_assistant_reply() {
    let home = tempfile::tempdir().expect("home");
    let workspace = tempfile::Builder::new()
        .prefix("otto-pty-workspace-")
        .tempdir()
        .expect("workspace");
    let (base_url, _requests) = scripted_provider::serve(scripted_provider::Script {
        replies: vec![scripted_provider::text_reply(REPLY)],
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
        .write_all(b"say it in markdown\r")
        .expect("type the prompt");
    wait_for_screen_text(&shared, "second item");
    wait_for_screen_text_gone(&shared, "Esc cancels turn");

    let screen = shared.screen.lock().unwrap().dump();
    for visible in [
        "Heading text",
        "bold word",
        "code span",
        "first item",
        "粗体中文",
        "结论：这是正文",
    ] {
        assert!(screen.contains(visible), "{visible:?} missing:\n{screen}");
    }
    for markup in ["**", "`code span`", "# Heading text"] {
        assert!(
            !screen.contains(markup),
            "literal {markup:?} on screen:\n{screen}"
        );
    }

    master.write_all(b"/exit\r").expect("type /exit");
    let status = child.wait().expect("wait for the child to exit");
    assert!(status.success(), "otto --ui tui exited with {status:?}");
}
