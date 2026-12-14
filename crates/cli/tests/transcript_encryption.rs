//! Drives the local REPL and default TUI through the real binary and a loopback-only provider.
#![cfg(feature = "env-encrypted-transcripts")]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

mod binary_harness;

use otto_assembly::fixtures::scripted_provider::{Script, serve, text_reply, tool_call_reply};

const FIRST_PROMPT: &str = "first turn synthetic plaintext marker";
const FIRST_REPLY: &str = "first answer synthetic plaintext marker";
const SECOND_PROMPT: &str = "second turn synthetic plaintext marker";
const SECOND_REPLY: &str = "second answer synthetic plaintext marker";
const THIRD_PROMPT: &str = "third turn synthetic plaintext marker";
const THIRD_REPLY: &str = "third answer synthetic plaintext marker";
const PASSPHRASE: &str = "synthetic transcript fixture passphrase";
const WRONG_PASSPHRASE: &str = "different synthetic fixture passphrase";
const PROVIDER_AUTH_ENV: &str = "OTTO_FIXTURE_PROVIDER_AUTH";

fn base_command(home: &Path, key: Option<&str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_otto"));
    command
        .env_clear()
        .env("HOME", home)
        .env("TMPDIR", home.join("tmp"))
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("SHELL", "/bin/sh")
        .env(PROVIDER_AUTH_ENV, "synthetic-loopback-fixture");
    if let Some(key) = key {
        command.env("OTTO_TRANSCRIPT_KEY", key);
    }
    command
}

#[test]
fn transcript_key_startup_errors_explain_how_to_retry() {
    let home = tempfile::tempdir().expect("temporary home");
    for (key, args, hint) in [
        (
            PASSPHRASE,
            &["plugin", "list"][..],
            "with your original arguments",
        ),
        (PASSPHRASE, &["serve"], "original arguments"),
        (PASSPHRASE, &["acp"], "original arguments"),
        (PASSPHRASE, &["--attach"], "original arguments"),
        (
            PASSPHRASE,
            &["--resume", "sample.jsonl"],
            "to open a plaintext transcript",
        ),
        (
            "",
            &["--prompt", FIRST_PROMPT],
            "Supply a non-empty passphrase",
        ),
    ] {
        let output = base_command(home.path(), Some(key))
            .args(args)
            .output()
            .expect("start otto");
        assert_eq!(output.status.code(), Some(1), "arguments: {args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("hint:") && stderr.contains(hint),
            "arguments: {args:?}: {stderr}"
        );
        assert!(stderr.contains("env -u OTTO_TRANSCRIPT_KEY otto"));
        assert!(!stderr.contains(PASSPHRASE));
        assert!(output.stdout.is_empty());
    }
    let missing_key = base_command(home.path(), None)
        .args(["--resume", "sample.jsonl.ottoenc"])
        .output()
        .expect("start otto without a passphrase");
    assert_eq!(missing_key.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&missing_key.stderr);
    assert!(stderr.contains("hint:") && stderr.contains("original passphrase"));
    assert!(!stderr.contains("env -u"));
    assert!(missing_key.stdout.is_empty());
    assert!(
        home.path()
            .read_dir()
            .expect("inspect home")
            .next()
            .is_none()
    );
}

fn command(home: &Path, workspace: &Path, key: Option<&str>, resume: Option<&Path>) -> Command {
    let mut command = base_command(home, key);
    command.arg("--cwd").arg(workspace);
    if let Some(path) = resume {
        command.arg("--resume").arg(path);
    }
    command
}

fn run_repl(
    home: &Path,
    workspace: &Path,
    key: Option<&str>,
    resume: Option<&Path>,
    prompt: &str,
) -> Output {
    let mut child = command(home, workspace, key, resume)
        .args(["--ui", "repl"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start isolated otto REPL");
    let mut stdin = child.stdin.take().expect("piped stdin");
    // A rejected resume may close stdin before the test can write its prompt.
    if let Err(error) = writeln!(stdin, "{prompt}") {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
    drop(stdin);
    child.wait_with_output().expect("wait for otto REPL")
}

fn files(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut entries = BTreeMap::new();
    for entry in fs::read_dir(root).expect("enumerate session directory") {
        let entry = entry.expect("read session entry");
        let path = entry.path();
        if entry.file_type().expect("read session entry type").is_dir() {
            entries.insert(path.clone(), None);
            entries.extend(files(&path));
        } else {
            entries.insert(
                path.clone(),
                Some(fs::read(path).expect("read session file")),
            );
        }
    }
    entries
}

fn assert_success(output: &Output, reply: &str) {
    assert!(
        output.status.success(),
        "REPL failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(reply),
        "REPL did not print the fixture reply"
    );
}

struct Fixture {
    _home_dir: tempfile::TempDir,
    _workspace_dir: tempfile::TempDir,
    home: PathBuf,
    workspace: PathBuf,
    served: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<String>>>,
}

fn fixture() -> Fixture {
    fixture_with(vec![text_reply(FIRST_REPLY), text_reply(SECOND_REPLY)])
}

fn fixture_with(replies: Vec<String>) -> Fixture {
    let home_dir = tempfile::tempdir().expect("temporary home");
    let workspace_dir = tempfile::tempdir().expect("temporary workspace");
    let home = home_dir.path().canonicalize().expect("canonical home");
    let workspace = workspace_dir
        .path()
        .canonicalize()
        .expect("canonical workspace");
    fs::create_dir(home.join("tmp")).expect("private temporary directory");
    fs::create_dir_all(home.join("Library/Caches")).expect("cache base");
    let config = home.join(".config/otto");
    fs::create_dir_all(&config).expect("config directory");
    let served = Arc::new(AtomicUsize::new(0));
    let (base_url, requests) = serve(Script {
        replies,
        served: Arc::clone(&served),
    });
    fs::write(
        config.join("config.toml"),
        binary_harness::model_config(&base_url, PROVIDER_AUTH_ENV),
    )
    .expect("configure only the loopback provider");
    Fixture {
        _home_dir: home_dir,
        _workspace_dir: workspace_dir,
        home,
        workspace,
        served,
        requests,
    }
}

fn only_transcript(entries: &BTreeMap<PathBuf, Option<Vec<u8>>>) -> (&Path, &[u8]) {
    let transcripts: Vec<_> = entries
        .iter()
        .filter_map(|(path, bytes)| bytes.as_ref().map(|bytes| (path, bytes)))
        .collect();
    let [(path, original)] = transcripts.as_slice() else {
        panic!("expected one file and no plaintext fallback in the session tree");
    };
    assert!(path.to_string_lossy().ends_with(".jsonl.ottoenc"));
    (path, original)
}

fn assert_encrypted_append(
    before: &BTreeMap<PathBuf, Option<Vec<u8>>>,
    appended: &BTreeMap<PathBuf, Option<Vec<u8>>>,
) {
    let (path, original) = only_transcript(before);
    assert!(
        before.keys().eq(appended.keys()),
        "resume changed the session inventory"
    );
    let ciphertext = appended[path].as_ref().expect("encrypted transcript");
    assert!(
        ciphertext.len() > original.len() && ciphertext.starts_with(original),
        "resume did not append to the original encrypted transcript"
    );
    for marker in [
        FIRST_PROMPT,
        FIRST_REPLY,
        SECOND_PROMPT,
        SECOND_REPLY,
        PASSPHRASE,
    ] {
        assert!(
            !ciphertext
                .windows(marker.len())
                .any(|window| window == marker.as_bytes()),
            "plaintext found in the encrypted transcript"
        );
    }
}

fn assert_resumed_context(requests: &[String]) {
    assert_eq!(requests.len(), 2);
    let request: serde_json::Value =
        serde_json::from_str(&requests[1]).expect("resume request JSON");
    let messages = request["messages"].as_array().expect("chat messages");
    // The runtime may add origin metadata as separate provider messages.
    let turns = [
        ("user", FIRST_PROMPT),
        ("assistant", FIRST_REPLY),
        ("user", SECOND_PROMPT),
    ];
    let mut messages = messages.iter();
    for (role, text) in turns {
        assert!(
            messages.any(|message| message["role"] == role && message["content"] == text),
            "resumed request omitted or reordered the {role} turn: {text}"
        );
    }
}

#[test]
fn unset_passphrase_preserves_plaintext_repl_and_explicit_resume() {
    let Fixture {
        _home_dir,
        _workspace_dir,
        home,
        workspace,
        ..
    } = fixture();
    let session_root = home.join(".otto/sessions");
    let created = run_repl(&home, &workspace, None, None, FIRST_PROMPT);
    assert_success(&created, FIRST_REPLY);
    let before = files(&session_root);
    let path = before
        .keys()
        .find(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .expect("ordinary JSONL transcript");
    let output = run_repl(&home, &workspace, None, Some(path), SECOND_PROMPT);
    assert_success(&output, SECOND_REPLY);
    let contents = fs::read_to_string(path).expect("existing plaintext JSONL");
    assert!(contents.contains(FIRST_PROMPT));
    assert!(contents.contains(SECOND_PROMPT));
}

#[test]
fn encrypted_repl_appends_context_and_rejects_resume_without_the_correct_key() {
    let fixture = fixture();
    let Fixture {
        home, workspace, ..
    } = &fixture;
    let session_root = home.join(".otto/sessions");
    let created = run_repl(home, workspace, Some(PASSPHRASE), None, FIRST_PROMPT);
    assert_success(&created, FIRST_REPLY);
    let before = files(&session_root);
    let (path, _) = only_transcript(&before);
    let stderr = String::from_utf8_lossy(&created.stderr);
    let announced_path = stderr
        .lines()
        .find_map(|line| line.strip_prefix("Encrypted transcript: "))
        .map(Path::new);
    assert_eq!(announced_path, Some(path));

    let resumed = run_repl(home, workspace, Some(PASSPHRASE), Some(path), SECOND_PROMPT);
    assert_success(&resumed, SECOND_REPLY);
    let appended = files(&session_root);
    assert_encrypted_append(&before, &appended);
    assert_resumed_context(
        &fixture
            .requests
            .lock()
            .expect("read captured provider requests"),
    );

    for (key, diagnostic) in [
        (Some(WRONG_PASSPHRASE), "cannot open encrypted transcript"),
        (
            None,
            "encrypted transcript resume requires OTTO_TRANSCRIPT_KEY",
        ),
    ] {
        let rejected = run_repl(
            home,
            workspace,
            key,
            Some(path),
            "must not reach the provider",
        );
        assert_eq!(rejected.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&rejected.stderr);
        assert!(
            stderr.contains(diagnostic),
            "missing encrypted resume diagnostic"
        );
        if key.is_none() {
            assert!(stderr.contains("hint:") && stderr.contains("original passphrase"));
            assert!(!stderr.contains("env -u"));
        }
        assert!(
            rejected.stdout.is_empty(),
            "a rejected resume started the REPL"
        );
        assert!(!stderr.contains(PASSPHRASE) && !stderr.contains(WRONG_PASSPHRASE));
        assert_eq!(
            fixture.served.load(Ordering::SeqCst),
            2,
            "rejected resume reached the provider"
        );
        assert!(
            files(&session_root) == appended,
            "rejected resume modified the session tree"
        );
    }
}

/// The default TUI: resume, `/new`, the resume picker, `/fork` and mouse copy.
#[cfg(unix)]
#[path = "transcript_encryption/tui.rs"]
mod tui;

/// Tools, sub-agents and the session commands outside the TUI.
#[path = "transcript_encryption/sessions.rs"]
mod sessions;
