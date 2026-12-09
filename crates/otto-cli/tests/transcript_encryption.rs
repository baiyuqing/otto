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

use otto::fixtures::scripted_provider::{Script, serve, text_reply, tool_call_reply};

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

#[cfg(unix)]
#[test]
fn encrypted_default_tui_resumes_context() {
    use binary_harness::pty::{spawn, wait_for_raw_bytes, wait_for_screen_text, wait_until};

    let fixture = fixture();
    let session_root = fixture.home.join(".otto/sessions");
    let run = |resume: Option<&Path>, prompt: &str, reply: &str| {
        // Real terminal stdin/stdout, with no --ui override, select the TUI.
        let mut command = command(&fixture.home, &fixture.workspace, Some(PASSPHRASE), resume);
        binary_harness::rex_title::configure(&mut command, &fixture.home);
        let rex = fixture.home.join("rex");
        let script = fs::read_to_string(&rex).expect("read Rex fixture script");
        let probe = fixture.home.join("rex-key-presence");
        if probe.exists() {
            fs::remove_file(&probe).expect("clear previous Rex probe");
        }
        // The startup title helper is an external child. Record only whether
        // the passphrase variable was set, never its value.
        let (shebang, body) = script.split_once('\n').expect("Rex fixture shebang");
        fs::write(
            &rex,
            format!(
                "{shebang}\nprintf '%s\\n' \"${{OTTO_TRANSCRIPT_KEY+present}}\" >> \"$HOME/rex-key-presence\"\n{body}"
            ),
        )
        .expect("add key presence probe to Rex fixture");
        let (mut master, mut child, shared) = spawn(command);
        wait_for_screen_text(&shared, "❯");
        assert_eq!(
            fs::read_to_string(&probe).expect("Rex startup helper ran"),
            "\n",
            "Rex startup helper inherited the transcript key"
        );
        write!(master, "{prompt}\r").expect("submit prompt");
        wait_for_screen_text(&shared, reply);
        wait_for_screen_text(&shared, "Enter no action · Esc no action");
        master.write_all(b"/quit\r").expect("type /quit");
        wait_for_raw_bytes(&shared, b"\x1b[?1049l");
        wait_until(&shared, "successful /quit", |_| {
            let Some(status) = child.try_wait().expect("poll Otto exit status") else {
                return false;
            };
            assert!(status.success(), "default TUI exited with {status}");
            true
        });
        assert!(
            fs::read_to_string(&probe)
                .expect("read Rex helper probe")
                .lines()
                .all(str::is_empty),
            "Rex helper inherited the transcript key"
        );
    };

    run(None, FIRST_PROMPT, FIRST_REPLY);
    let before = files(&session_root);
    let (path, _) = only_transcript(&before);
    run(Some(path), SECOND_PROMPT, SECOND_REPLY);
    assert_encrypted_append(&before, &files(&session_root));
    assert_resumed_context(
        &fixture
            .requests
            .lock()
            .expect("read captured provider requests"),
    );
}

#[cfg(unix)]
#[test]
fn encrypted_tui_creates_new_sessions_and_resumes_another_encrypted_transcript() {
    use binary_harness::pty::{
        spawn, wait_for_raw_bytes, wait_for_screen_text, wait_for_screen_text_gone, wait_until,
    };

    let fixture = fixture_with(vec![
        text_reply(FIRST_REPLY),
        text_reply(THIRD_REPLY),
        text_reply(SECOND_REPLY),
    ]);
    let Fixture {
        home, workspace, ..
    } = &fixture;
    let session_root = home.join(".otto/sessions");
    let created = run_repl(home, workspace, Some(PASSPHRASE), None, FIRST_PROMPT);
    assert_success(&created, FIRST_REPLY);
    let before = files(&session_root);
    let (resumed, original) = only_transcript(&before);
    let resumed_id = resumed
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".jsonl.ottoenc"))
        .expect("encrypted transcript ID");

    let mut command = command(home, workspace, Some(PASSPHRASE), None);
    binary_harness::rex_title::configure(&mut command, home);
    let (mut master, mut child, shared) = spawn(command);
    wait_for_screen_text(&shared, "❯");
    // The suffix selects the target type; this process never opens plaintext.
    write!(
        master,
        "/resume {}\r",
        workspace.join("plain.jsonl").display()
    )
    .expect("type plaintext /resume");
    wait_for_screen_text(&shared, "can resume only another .jsonl.ottoenc");
    // The failed operation stays on its surface until dismissed.
    master.write_all(b"\x1b").expect("close the failed /resume");
    wait_for_screen_text_gone(&shared, "Esc back");
    // The first message creates this TUI's encrypted transcript.
    write!(master, "{THIRD_PROMPT}\r").expect("submit prompt");
    wait_for_screen_text(&shared, THIRD_REPLY);
    wait_for_screen_text(&shared, "Enter no action · Esc no action");
    let written = files(&session_root);
    let [(created_path, _)] = written
        .iter()
        .filter(|(path, bytes)| bytes.is_some() && !before.contains_key(*path))
        .collect::<Vec<_>>()[..]
    else {
        panic!("expected the TUI's first message to create one transcript");
    };
    let created_path = created_path.clone();
    let created_id = created_path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".jsonl.ottoenc"))
        .expect("created encrypted transcript ID")
        .to_owned();
    // /new switches to a session that writes nothing until its first message.
    master.write_all(b"/new\r").expect("type /new");
    wait_for_screen_text(&shared, "Session: ");
    wait_for_screen_text_gone(&shared, "Loading…");
    // The picker lists both transcripts newest first. Select the older one.
    master
        .write_all(b"/resume\r")
        .expect("open the resume picker");
    wait_for_screen_text(&shared, &created_id);
    wait_for_screen_text(&shared, resumed_id);
    master
        .write_all(b"\x1b[B\r")
        .expect("select the older transcript");
    wait_for_screen_text(&shared, "Resumed: ");
    write!(master, "{SECOND_PROMPT}\r").expect("submit prompt");
    wait_for_screen_text(&shared, SECOND_REPLY);
    wait_for_screen_text(&shared, "Enter no action · Esc no action");
    master.write_all(b"/quit\r").expect("type /quit");
    wait_for_raw_bytes(&shared, b"\x1b[?1049l");
    wait_until(&shared, "successful /quit", |_| {
        let Some(status) = child.try_wait().expect("poll Otto exit status") else {
            return false;
        };
        assert!(status.success(), "TUI exited with {status}");
        true
    });

    let after = files(&session_root);
    let added: Vec<_> = after
        .iter()
        .filter(|(path, bytes)| bytes.is_some() && !before.contains_key(*path))
        .map(|(path, _)| path.clone())
        .collect();
    assert_eq!(
        added,
        [created_path],
        "the empty /new session wrote a file, or a plaintext file was written"
    );
    let appended = after[resumed].as_ref().expect("resumed transcript");
    assert!(
        appended.len() > original.len() && appended.starts_with(original),
        "in-session resume did not append to the selected encrypted transcript"
    );
    for bytes in after.values().flatten() {
        for marker in [
            FIRST_PROMPT,
            FIRST_REPLY,
            SECOND_PROMPT,
            SECOND_REPLY,
            THIRD_PROMPT,
            THIRD_REPLY,
            PASSPHRASE,
        ] {
            assert!(
                !bytes
                    .windows(marker.len())
                    .any(|window| window == marker.as_bytes()),
                "plaintext found in the session tree"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn encrypted_tui_copies_a_mouse_selection_to_the_clipboard() {
    use binary_harness::pty::{spawn, wait_for_raw_bytes, wait_for_screen_text, wait_until};
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = fixture();
    let Fixture {
        home, workspace, ..
    } = &fixture;
    let clipboard = home.join("clipboard");
    let probe = home.join("clipboard-key-presence");
    // Stands in for the platform clipboard helper. Records the copied text
    // and only whether the passphrase variable was set, never its value.
    for helper in ["pbcopy", "wl-copy"] {
        let path = home.join(helper);
        fs::write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"${OTTO_TRANSCRIPT_KEY+present}\" >> \"$HOME/clipboard-key-presence\"\ncat > \"$HOME/clipboard\"\n",
        )
        .expect("write fake clipboard helper");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
            .expect("make fake clipboard helper executable");
    }

    let mut command = command(home, workspace, Some(PASSPHRASE), None);
    binary_harness::rex_title::configure(&mut command, home);
    let (mut master, mut child, shared) = spawn(command);
    wait_for_screen_text(&shared, "❯");
    write!(master, "{FIRST_PROMPT}\r").expect("submit prompt");
    wait_for_screen_text(&shared, FIRST_REPLY);
    wait_for_screen_text(&shared, "Enter no action · Esc no action");

    let (row, col) = {
        let screen = shared.screen.lock().expect("read screen").dump();
        screen
            .lines()
            .enumerate()
            .find_map(|(row, line)| {
                line.find(FIRST_REPLY)
                    .map(|byte| (row, line[..byte].chars().count()))
            })
            .expect("reply on screen")
    };
    // SGR mouse reports are 1-based: press, drag with the left button held,
    // then release over the last character of the reply.
    let (row, start, end) = (row + 1, col + 1, col + FIRST_REPLY.len());
    write!(
        master,
        "\x1b[<0;{start};{row}M\x1b[<32;{end};{row}M\x1b[<0;{end};{row}m"
    )
    .expect("drag across the reply");
    wait_until(&shared, "clipboard helper output", |_| {
        fs::read_to_string(&clipboard).is_ok_and(|text| text.contains(FIRST_REPLY))
    });
    assert_eq!(
        fs::read_to_string(&probe).expect("clipboard helper ran"),
        "\n",
        "the clipboard helper inherited the transcript key"
    );

    master.write_all(b"/quit\r").expect("type /quit");
    wait_for_raw_bytes(&shared, b"\x1b[?1049l");
    wait_until(&shared, "successful /quit", |_| {
        let Some(status) = child.try_wait().expect("poll Otto exit status") else {
            return false;
        };
        assert!(status.success(), "TUI exited with {status}");
        true
    });
}

#[test]
fn encrypted_repl_runs_tools_and_resumes_the_tool_transcript() {
    const FILE_TEXT: &str = "synthetic workspace file marker";
    let fixture = fixture_with(vec![
        tool_call_reply("call-1", "read", r#"{"path":"notes.txt"}"#),
        text_reply(FIRST_REPLY),
        text_reply(SECOND_REPLY),
    ]);
    let Fixture {
        home, workspace, ..
    } = &fixture;
    fs::write(workspace.join("notes.txt"), FILE_TEXT).expect("write workspace file");
    let session_root = home.join(".otto/sessions");

    let created = run_repl(home, workspace, Some(PASSPHRASE), None, FIRST_PROMPT);
    assert_success(&created, FIRST_REPLY);
    let requests = fixture.requests.lock().expect("read requests").clone();
    let first: serde_json::Value = serde_json::from_str(&requests[0]).expect("request JSON");
    let tools: Vec<_> = first["tools"]
        .as_array()
        .expect("tool definitions")
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    for name in ["read", "bash", "write", "edit"] {
        assert!(
            tools.contains(&name),
            "encrypted session omitted the {name} tool"
        );
    }
    assert!(
        requests[1].contains(FILE_TEXT),
        "the read result did not reach the next request"
    );

    let before = files(&session_root);
    let (path, ciphertext) = only_transcript(&before);
    for marker in [FIRST_PROMPT, FIRST_REPLY, FILE_TEXT, PASSPHRASE] {
        assert!(
            !ciphertext
                .windows(marker.len())
                .any(|window| window == marker.as_bytes()),
            "plaintext found in the encrypted transcript"
        );
    }

    let resumed = run_repl(home, workspace, Some(PASSPHRASE), Some(path), SECOND_PROMPT);
    assert_success(&resumed, SECOND_REPLY);
    let requests = fixture.requests.lock().expect("read requests");
    assert_eq!(requests.len(), 3);
    assert!(
        requests[2].contains(FILE_TEXT),
        "the resumed request omitted the tool result"
    );
}

#[test]
fn encrypted_sub_agent_writes_no_plaintext_transcript() {
    const CHILD_PROMPT: &str = "synthetic child prompt marker";
    let child_call = format!(r#"{{"prompt":"{CHILD_PROMPT}"}}"#);
    // Every later reply is text, so the parent and the child may take them in
    // either order.
    let fixture = fixture_with(vec![
        tool_call_reply("call-agent", "agent", &child_call),
        text_reply(FIRST_REPLY),
        text_reply(FIRST_REPLY),
        text_reply(FIRST_REPLY),
    ]);
    let Fixture {
        home, workspace, ..
    } = &fixture;
    let session_root = home.join(".otto/sessions");

    let output = run_repl(home, workspace, Some(PASSPHRASE), None, FIRST_PROMPT);
    assert_success(&output, FIRST_REPLY);
    let requests = fixture.requests.lock().expect("read requests");
    assert!(
        requests
            .iter()
            .skip(1)
            .any(|body| body.contains(CHILD_PROMPT)),
        "the sub-agent did not run"
    );
    drop(requests);
    let entries = files(&session_root);
    let transcripts: BTreeMap<_, _> = entries
        .iter()
        .filter(|(path, _)| path.to_string_lossy().ends_with(".jsonl.ottoenc"))
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect();
    let (transcript, ciphertext) = only_transcript(&transcripts);
    let id = transcript
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".jsonl.ottoenc"))
        .expect("encrypted transcript ID");
    assert!(
        entries.values().filter(|bytes| bytes.is_none()).count() == 1,
        "the session tree gained a sub-agent transcript directory"
    );
    // The child's transcript stays in memory. Its finished-task notice waits
    // in the parent's plaintext inbox sidecar until the next turn delivers it.
    let inbox = transcript.with_file_name(format!("{id}.inbox.json"));
    for (path, bytes) in &entries {
        assert!(
            bytes.is_none() || path == transcript || *path == inbox,
            "unexpected file beside the encrypted transcript: {path:?}"
        );
    }
    for marker in [FIRST_PROMPT, CHILD_PROMPT, PASSPHRASE] {
        assert!(
            !ciphertext
                .windows(marker.len())
                .any(|window| window == marker.as_bytes()),
            "plaintext found in the encrypted transcript"
        );
    }
}

fn run_args(home: &Path, workspace: &Path, key: Option<&str>, args: &[&str]) -> Output {
    let mut command = if args.first() == Some(&"delete") {
        // `delete` must be the first argument and takes the workspace from
        // the working directory.
        let mut command = base_command(home, key);
        command.current_dir(workspace);
        command
    } else {
        command(home, workspace, key, None)
    };
    command
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run isolated otto")
}

#[test]
fn encrypted_prompt_continue_archive_and_delete_use_encrypted_transcripts() {
    let fixture = fixture();
    let Fixture {
        home, workspace, ..
    } = &fixture;
    let session_root = home.join(".otto/sessions");

    let created = run_args(
        home,
        workspace,
        Some(PASSPHRASE),
        &["--prompt", FIRST_PROMPT],
    );
    assert_success(&created, FIRST_REPLY);
    let before = files(&session_root);
    let (path, _) = only_transcript(&before);
    let path = path.to_path_buf();
    let stderr = String::from_utf8_lossy(&created.stderr);
    assert!(
        stderr
            .lines()
            .any(|line| line.strip_prefix("Encrypted transcript: ") == path.to_str()),
        "the transcript path was not reported at exit"
    );

    let continued = run_args(
        home,
        workspace,
        Some(PASSPHRASE),
        &["--continue", "--prompt", SECOND_PROMPT],
    );
    assert_success(&continued, SECOND_REPLY);
    assert_encrypted_append(&before, &files(&session_root));
    assert_resumed_context(
        &fixture
            .requests
            .lock()
            .expect("read captured provider requests"),
    );

    let id = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".jsonl.ottoenc"))
        .expect("encrypted transcript ID")
        .to_owned();
    // Archive and delete derive the key to check the transcript, so another
    // passphrase cannot remove it.
    for args in [
        vec!["--archive", path.to_str().expect("UTF-8 path")],
        vec!["delete", id.as_str(), "--force"],
    ] {
        let refused = run_args(home, workspace, Some(WRONG_PASSPHRASE), &args);
        assert!(
            !refused.status.success(),
            "{args:?} succeeded with another passphrase"
        );
        assert!(
            !String::from_utf8_lossy(&refused.stderr).contains("unexpected"),
            "{args:?} was rejected as a command-line error"
        );
    }
    assert!(path.exists());

    let archived = run_args(
        home,
        workspace,
        Some(PASSPHRASE),
        &["--archive", path.to_str().expect("UTF-8 path")],
    );
    assert!(
        archived.status.success(),
        "archive failed: {}",
        String::from_utf8_lossy(&archived.stderr)
    );
    let archived_path = path
        .parent()
        .expect("session directory")
        .join("archive")
        .join(path.file_name().expect("transcript name"));
    assert!(!path.exists() && archived_path.exists());

    let deleted = run_args(
        home,
        workspace,
        Some(PASSPHRASE),
        &["delete", &id, "--force"],
    );
    assert!(
        deleted.status.success(),
        "delete failed: {}",
        String::from_utf8_lossy(&deleted.stderr)
    );
    assert!(
        files(&session_root).values().all(Option::is_none),
        "a session file remained after delete"
    );
}
