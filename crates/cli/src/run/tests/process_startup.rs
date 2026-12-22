//! `run_process` paths that need no network: option checks, prompt files and
//! exit codes, with a scripted provider in place of a real one.

use super::*;
use otto_subagent::doubles::{FakeProvider, RouteStep, assistant_text, last_user_text, match_any};

struct Fixture {
    directory: tempfile::TempDir,
    provider: Arc<FakeProvider>,
    key: String,
    environment: Vec<String>,
    _guard: otto_assembly::fixtures::ProviderGuard,
}

impl Fixture {
    /// A home whose provider answers every request with `step`.
    fn new(step: RouteStep) -> Self {
        let directory = tempfile::tempdir().expect("directory");
        let home = directory.path().join("home");
        std::fs::create_dir_all(home.join(".config/otto")).expect("config dir");
        std::fs::create_dir_all(directory.path().join("workspace")).expect("workspace");
        std::fs::write(
            home.join(".config/otto/config.toml"),
            r#"
default_model = "alpha/gpt-test"

[providers.alpha]
type = "openai-compatible"
base_url = "https://api.openai.com/v1"
api_key_env = "ALPHA_KEY"
models."gpt-test" = {}
models."gpt-other" = {}

[memory]
enabled = false

[mcp]
enabled = false

[sandbox]
driver = "off"
"#,
        )
        .expect("write config");
        let provider = FakeProvider::new();
        provider.add_route(match_any, vec![step]);
        let guard = otto_assembly::fixtures::register_provider(
            home.to_string_lossy().into_owned(),
            provider.clone(),
        );
        Self {
            directory,
            provider,
            key: "synthetic-key".into(),
            environment: Vec::new(),
            _guard: guard,
        }
    }

    fn with_key(mut self, key: String) -> Self {
        self.key = key;
        self
    }

    fn replying() -> Self {
        Self::new(assistant_text("scripted reply", Default::default()))
    }

    /// Replaces `from` in the configuration file with `to`.
    fn configure(&self, from: &str, to: &str) {
        let path = self.path("home/.config/otto/config.toml");
        let text = std::fs::read_to_string(&path).expect("read config");
        assert!(text.contains(from));
        std::fs::write(&path, text.replacen(from, to, 1)).expect("write config");
    }

    fn path(&self, name: &str) -> String {
        self.directory
            .path()
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    /// Runs `otto <args> --cwd <workspace>`.
    async fn run(
        &self,
        args: &[&str],
        input: &str,
        passphrase: Option<&str>,
        cancel: &CancellationToken,
    ) -> (i32, String, String) {
        let workspace = self.path("workspace");
        let args: Vec<String> = args
            .iter()
            .copied()
            .chain(["--cwd", &workspace])
            .map(str::to_owned)
            .collect();
        let mut environment = entries(&[
            &format!("HOME={}", self.path("home")),
            &format!("ALPHA_KEY={}", self.key),
        ]);
        environment.extend(
            self.environment
                .iter()
                .map(|entry| entry.as_bytes().to_vec()),
        );
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // The future is large in debug builds; keep it off the 2 MiB test stack.
        let code = Box::pin(run_process(
            &args,
            Box::new(Cursor::new(input.as_bytes().to_vec())),
            &mut stdout,
            &mut stderr,
            environment,
            false,
            cancel,
            &crate::terminate::Terminate::new(),
            passphrase.map(|key| zeroize::Zeroizing::new(key.as_bytes().to_vec())),
        ))
        .await;
        (
            code,
            String::from_utf8(stdout).expect("stdout"),
            String::from_utf8(stderr).expect("stderr"),
        )
    }
}

#[tokio::test]
async fn a_one_shot_prompt_prints_the_reply_and_a_failure_exits_one() {
    let fixture = Fixture::replying();
    let cancel = CancellationToken::new();
    let (code, stdout, stderr) = fixture.run(&["--prompt", "hello"], "", None, &cancel).await;
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("scripted reply"), "{stdout}");

    let failing = Fixture::new(RouteStep::Fail("synthetic failure".into()));
    let cancel = CancellationToken::new();
    let (code, _, stderr) = failing.run(&["--prompt", "hello"], "", None, &cancel).await;
    assert_eq!(code, 1);
    // The one-shot frontend has already printed the error.
    assert!(!stderr.contains("otto: REPL:"), "{stderr}");
}

#[tokio::test]
async fn cancelling_a_one_shot_prompt_exits_130() {
    let fixture = Fixture::replying();
    let cancel = CancellationToken::new();
    fixture.provider.set_hook({
        let cancel = cancel.clone();
        Arc::new(move |_, _| {
            cancel.cancel();
            Box::pin(async {})
        })
    });
    let (code, _, stderr) = fixture.run(&["--prompt", "hello"], "", None, &cancel).await;
    assert_eq!(code, 130, "{stderr}");
}

#[tokio::test]
async fn acp_attach_does_not_require_a_terminal() {
    let fixture = Fixture::replying();
    let socket = fixture.path("missing.sock");
    let (_, _, stderr) = fixture
        .run(
            &["acp", "--attach", "--socket", &socket],
            "",
            None,
            &CancellationToken::new(),
        )
        .await;
    assert!(!stderr.contains("requires terminal"), "{stderr}");
}

#[tokio::test]
async fn a_prompt_file_is_accepted_up_to_the_size_limit() {
    let fixture = Fixture::replying();
    let path = fixture.path("prompt.txt");
    let argument = format!("@{path}");
    for (length, accepted) in [
        (5, true),
        (MAX_PROMPT_BYTES, true),
        (MAX_PROMPT_BYTES + 1, false),
    ] {
        std::fs::write(&path, "a".repeat(length)).expect("write prompt");
        let before = fixture.provider.requests().len();
        let (code, _, stderr) = fixture
            .run(
                &["--no-session", "--prompt", &argument],
                "",
                None,
                &CancellationToken::new(),
            )
            .await;
        let requests = fixture.provider.requests();
        if accepted {
            assert_eq!(code, 0, "{length} bytes: {stderr}");
            let text = last_user_text(requests.last().expect("a request"));
            assert_eq!(text.matches('a').count(), length);
        } else {
            assert_eq!(code, 1);
            assert!(stderr.contains("file is too large"), "{stderr}");
            assert_eq!(requests.len(), before);
        }
    }
}

/// A secret above the redaction limit closes the redaction boundary. Stored
/// sessions may hold it, so every option that opens one is refused.
#[tokio::test]
async fn stored_session_options_are_refused_when_redaction_is_incomplete() {
    let fixture = Fixture::replying().with_key("k".repeat(2 << 20));
    for (args, refused) in [
        (&["--archive", "s.jsonl"][..], true),
        (&["--resume", "s.jsonl"], true),
        (&["--continue"], true),
        (&["serve"], true),
        (&["acp"], true),
        (&["--no-session", "--prompt", "hello"], false),
    ] {
        let (_, _, stderr) = fixture.run(args, "", None, &CancellationToken::new()).await;
        assert_eq!(
            stderr.contains(SESSION_OPERATION_UNAVAILABLE),
            refused,
            "{args:?}: {stderr}"
        );
    }
}

#[tokio::test]
async fn a_new_session_starts_with_the_latest_recorded_model() {
    let fixture = Fixture::replying();
    let mut models = Vec::new();
    for args in [
        &["--model", "alpha/gpt-other", "--prompt", "first"][..],
        &["--prompt", "second"],
        &["--no-session", "--prompt", "third"],
    ] {
        let (code, _, stderr) = fixture.run(args, "", None, &CancellationToken::new()).await;
        assert_eq!(code, 0, "{args:?}: {stderr}");
        models.push(fixture.provider.requests().pop().expect("request").model);
    }
    assert_eq!(models, ["gpt-other", "gpt-other", "gpt-test"]);
}

#[tokio::test]
async fn continue_reopens_the_latest_session_until_it_is_archived() {
    let fixture = Fixture::replying();
    let run = async |args: &[&str]| fixture.run(args, "", None, &CancellationToken::new()).await;
    let (code, _, stderr) = run(&["--prompt", "first"]).await;
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = run(&["--continue", "--prompt", "second"]).await;
    assert_eq!(code, 0, "{stderr}");
    // The continued session sends the first turn again.
    let messages = fixture.provider.requests().pop().expect("request").messages;
    assert!(messages.iter().any(|message| message.text() == "first"));

    let sessions = std::path::PathBuf::from(fixture.path("home/.otto/sessions"));
    let session = std::fs::read_dir(&sessions)
        .expect("session root")
        .flat_map(|entry| std::fs::read_dir(entry.expect("entry").path()).expect("workspace"))
        .map(|entry| entry.expect("entry").path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .expect("one session file");
    let (code, stdout, stderr) = run(&["--archive", &session.to_string_lossy()]).await;
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.starts_with("Archived: "), "{stdout}");
    assert!(!session.exists());

    let (code, _, stderr) = run(&["--continue", "--prompt", "third"]).await;
    assert_eq!(code, 1);
    assert!(
        stderr.contains("no session found for workspace"),
        "{stderr}"
    );
}

#[cfg(feature = "env-encrypted-transcripts")]
#[tokio::test]
async fn a_transcript_passphrase_is_accepted_only_for_local_encrypted_sessions() {
    let unsupported = encrypted::UNSUPPORTED;
    let requires_key = otto_controller::ENCRYPTED_RESUME_REQUIRES_KEY;
    let wrong_target = otto_controller::ENCRYPTED_RESUME_TARGET;
    let encrypted_path = format!("s{}", encrypted::SUFFIX);
    let fixture = Fixture::replying();
    let key = Some("synthetic passphrase");
    for (args, passphrase, expected) in [
        (&["mcp", "list"][..], key, Some(unsupported)),
        (&["serve"], key, Some(unsupported)),
        (&["--attach"], key, Some(unsupported)),
        (&["--resume", "s.jsonl"], key, Some(wrong_target)),
        (&["--resume", &encrypted_path], None, Some(requires_key)),
        (&["--resume", &encrypted_path], key, None),
        // This fixture appends `--cwd`, which the grammar of `delete` refuses.
        (&["delete", "s"], key, None),
        (&["--resume", "s.jsonl"], None, None),
        (&["--prompt", "hello"], key, None),
        (&["--prompt", "hello"], None, None),
    ] {
        let (_, _, stderr) = fixture
            .run(args, "", passphrase, &CancellationToken::new())
            .await;
        for message in [unsupported, requires_key, wrong_target] {
            assert_eq!(
                stderr.contains(message),
                expected == Some(message),
                "{args:?}: {stderr}"
            );
        }
    }
}

#[cfg(feature = "env-encrypted-transcripts")]
#[tokio::test]
async fn an_encrypted_session_reports_its_transcript_only_after_a_message() {
    let fixture = Fixture::replying();
    for (args, reported) in [
        (&["--ui", "repl"][..], false),
        (&["--prompt", "hello"], true),
    ] {
        let (code, _, stderr) = fixture
            .run(
                args,
                "",
                Some("synthetic passphrase"),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(code, 0, "{args:?}: {stderr}");
        assert_eq!(
            stderr.contains("Encrypted transcript: "),
            reported,
            "{args:?}: {stderr}"
        );
    }
}

#[cfg(feature = "env-encrypted-transcripts")]
#[tokio::test]
async fn an_encrypted_session_is_refused_when_redaction_is_incomplete() {
    let fixture = Fixture::replying().with_key("k".repeat(2 << 20));
    let (code, _, stderr) = fixture
        .run(
            &["--prompt", "hello"],
            "",
            Some("synthetic passphrase"),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(code, 1);
    assert!(stderr.contains(SESSION_OPERATION_UNAVAILABLE), "{stderr}");
}

#[tokio::test]
async fn the_unattended_turn_timeout_applies_to_one_shot_prompts_only() {
    let fixture = Fixture::replying();
    fixture.configure(
        "[memory]",
        "[agent]\nunattended_turn_timeout = \"200ms\"\n\n[memory]",
    );
    fixture.provider.set_hook(Arc::new(|cancel, _| {
        Box::pin(async move {
            tokio::select! {
                () = cancel.cancelled() => {}
                () = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
            }
        })
    }));
    for (args, input, expected) in [
        (&["--no-session", "--prompt", "hello"][..], "", false),
        (&["--no-session", "--ui", "repl"], "hello\n", true),
    ] {
        let (_, stdout, stderr) = fixture
            .run(args, input, None, &CancellationToken::new())
            .await;
        assert_eq!(
            stdout.contains("scripted reply"),
            expected,
            "{args:?}: {stdout}{stderr}"
        );
    }
}

/// A one-shot prompt connects MCP servers before the turn, so the turn waits
/// for a server that takes one second to exit.
#[tokio::test]
async fn a_one_shot_prompt_waits_for_its_mcp_servers() {
    let fixture = Fixture::replying();
    let marker = fixture.path("connected");
    fixture.configure(
        "[mcp]\nenabled = false",
        &format!(
            "[mcp]\nenabled = true\n\n[mcp.servers.slow]\ntransport = \"stdio\"\n\
             command = \"/bin/sh\"\nargs = [\"-c\", \"/bin/sleep 1; : > '{marker}'\"]"
        ),
    );
    let (code, _, stderr) = fixture
        .run(
            &["--no-session", "--prompt", "hello"],
            "",
            None,
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(code, 0, "{stderr}");
    assert!(Path::new(&marker).exists(), "{stderr}");
}

#[tokio::test]
async fn cancelling_after_the_reply_exits_130() {
    struct CancelOnReply(CancellationToken, Vec<u8>);
    impl Write for CancelOnReply {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.1.extend_from_slice(bytes);
            if String::from_utf8_lossy(&self.1).contains("scripted reply") {
                self.0.cancel();
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let fixture = Fixture::replying();
    let cancel = CancellationToken::new();
    let mut stdout = CancelOnReply(cancel.clone(), Vec::new());
    let mut stderr = Vec::new();
    let args = [
        "--no-session",
        "--prompt",
        "hello",
        "--cwd",
        &fixture.path("workspace"),
    ]
    .map(str::to_owned);
    let code = Box::pin(run(
        &args,
        Box::new(Cursor::new(Vec::new())),
        &mut stdout,
        &mut stderr,
        entries(&[
            &format!("HOME={}", fixture.path("home")),
            "ALPHA_KEY=synthetic-key",
        ]),
        false,
        &cancel,
        &crate::terminate::Terminate::new(),
    ))
    .await;
    assert_eq!(code, 130, "{}", String::from_utf8_lossy(&stderr));
}

/// Needs a bound Unix socket.
#[tokio::test]
async fn the_repl_reports_its_pane_to_herdr_and_a_one_shot_prompt_does_not() {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let mut fixture = Fixture::replying();
    let socket = fixture.path("herdr.sock");
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind");
    fixture.environment = vec![
        "HERDR_ENV=1".into(),
        "HERDR_PANE_ID=pane-1".into(),
        format!("HERDR_SOCKET_PATH={socket}"),
    ];
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let server = tokio::spawn({
        let requests = Arc::clone(&requests);
        async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut line = String::new();
                let _ = BufReader::new(stream).read_line(&mut line).await;
                requests.lock().expect("requests").push(line);
            }
        }
    });
    for (args, reported) in [
        (&["--no-session", "--prompt", "hello"][..], false),
        (&["--no-session", "--ui", "repl"], true),
    ] {
        let (code, _, stderr) = fixture.run(args, "", None, &CancellationToken::new()).await;
        assert_eq!(code, 0, "{args:?}: {stderr}");
        let requests = std::mem::take(&mut *requests.lock().expect("requests"));
        assert_eq!(
            requests.iter().any(|request| request.contains("pane-1")),
            reported,
            "{args:?}: {requests:?}"
        );
    }
    server.abort();
}
