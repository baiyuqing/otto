use super::*;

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
    for name in ["read", "run_process", "write", "edit"] {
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
fn encrypted_sub_agent_writes_an_encrypted_child_transcript() {
    const CHILD_PROMPT: &str = "synthetic child prompt marker";
    let child_call = format!(r#"{{"prompt":"{CHILD_PROMPT}"}}"#);
    // Every later reply is text, so the parent and the child may take them in
    // either order.
    let mut replies = vec![tool_call_reply("call-agent", "agent", &child_call)];
    replies.extend((0..5).map(|_| text_reply(FIRST_REPLY)));
    let fixture = fixture_with(replies);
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
    let mut transcripts: Vec<_> = entries
        .iter()
        .filter(|(path, _)| path.to_string_lossy().ends_with(".jsonl.ottoenc"))
        .collect();
    // The session transcript is one directory above its sub-agent transcript.
    transcripts.sort_by_key(|(path, _)| path.components().count());
    let [(parent, Some(parent_bytes)), (child, Some(child_bytes))] = transcripts.as_slice() else {
        panic!("expected the session transcript and one sub-agent transcript");
    };
    let id = parent
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".jsonl.ottoenc"))
        .expect("encrypted transcript ID");
    assert_eq!(child.parent(), Some(parent.with_file_name(id).as_path()));
    assert!(
        child
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("t1-")),
        "the child transcript is named after its task"
    );
    assert!(child_bytes.starts_with(b"OTTOENC-DRAFT\0\x03\0"));
    assert_eq!(
        child_bytes[16..32],
        parent_bytes[16..32],
        "the parent's salt"
    );
    // Sidecars such as the parent's inbox stay plaintext; no transcript does.
    for path in entries.keys() {
        let name = path.to_string_lossy();
        let plaintext = name.ends_with(".jsonl")
            || (name.contains(".jsonl.") && !name.ends_with(".jsonl.ottoenc"));
        assert!(
            !plaintext,
            "plaintext transcript in the session tree: {path:?}"
        );
    }
    for bytes in [parent_bytes, child_bytes] {
        for marker in [FIRST_PROMPT, CHILD_PROMPT, PASSPHRASE] {
            assert!(
                !bytes
                    .windows(marker.len())
                    .any(|window| window == marker.as_bytes()),
                "plaintext found in an encrypted transcript"
            );
        }
    }

    // Resuming reads the child transcript back for task recovery.
    let resumed = run_repl(
        home,
        workspace,
        Some(PASSPHRASE),
        Some(parent),
        SECOND_PROMPT,
    );
    assert_success(&resumed, FIRST_REPLY);
    let stderr = String::from_utf8_lossy(&resumed.stderr);
    assert!(
        !stderr.contains("recovery"),
        "the child transcript was not read back: {stderr}"
    );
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

#[test]
fn encrypted_workflow_step_writes_an_encrypted_transcript() {
    use std::time::{Duration, Instant};
    const STEP_PROMPT: &str = "synthetic workflow step prompt marker";
    const INPUT: &str = "synthetic workflow input marker";
    let start = format!(r#"{{"name":"review","input":"{INPUT}"}}"#);
    // The parent and the step may take the text replies in either order.
    let mut replies = vec![tool_call_reply("call-start", "workflow_start", &start)];
    replies.extend((0..5).map(|_| text_reply(FIRST_REPLY)));
    let fixture = fixture_with(replies);
    let Fixture {
        home, workspace, ..
    } = &fixture;
    let agent = home.join(".otto/agents/review");
    fs::create_dir_all(&agent).expect("agent directory");
    fs::write(
        agent.join("AGENT.md"),
        "---\nname: review\ndescription: Review fixture.\ntools: read\n---\nReview.",
    )
    .expect("agent definition");
    let flows = home.join(".otto/workflows");
    fs::create_dir_all(&flows).expect("workflow directory");
    fs::write(
        flows.join("review.toml"),
        format!("version=1\n[[steps]]\nid='one'\nagent='review'\nprompt='{STEP_PROMPT}'\n"),
    )
    .expect("workflow definition");

    // `--yolo` approves the bounded `workflow_start`. Stdin stays open while
    // the step runs: closing it ends the process, which cancels the run.
    let mut child = command(home, workspace, Some(PASSPHRASE), None)
        .args(["--ui", "repl", "--yolo"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start isolated otto REPL");
    let mut stdin = child.stdin.take().expect("piped stdin");
    writeln!(stdin, "{FIRST_PROMPT}").expect("write prompt");
    let db = home.join(".otto/workflows.db");
    let workspace_name = workspace.to_string_lossy();
    let deadline = Instant::now() + Duration::from_secs(60);
    let run = loop {
        let finished = otto_runtime::workflow::observer::runs(&db, &workspace_name, 10)
            .ok()
            .and_then(|list| list.runs.into_iter().next())
            .filter(|run| matches!(run.status.as_str(), "succeeded" | "failed" | "canceled"));
        if let Some(run) = finished {
            break run;
        }
        assert!(Instant::now() < deadline, "the workflow did not finish");
        std::thread::sleep(Duration::from_millis(100));
    };
    drop(stdin);
    let output = child.wait_with_output().expect("wait for otto REPL");
    assert_success(&output, FIRST_REPLY);
    assert_eq!(
        run.status,
        "succeeded",
        "run: {:?}",
        otto_runtime::workflow::observer::run(&db, &workspace_name, &run.id)
    );

    let step_root = home.join(".otto/workflow-sessions");
    let written = files(&step_root);
    let transcripts: Vec<_> = written
        .iter()
        .filter_map(|(path, bytes)| Some((path, bytes.as_deref()?)))
        .collect();
    let [(path, bytes)] = transcripts.as_slice() else {
        panic!("expected one step transcript: {written:?}");
    };
    assert!(path.to_string_lossy().ends_with(".jsonl.ottoenc"));
    assert!(bytes.starts_with(b"OTTOENC-DRAFT\0\x02\0"));
    for marker in [STEP_PROMPT, INPUT, FIRST_REPLY, PASSPHRASE] {
        assert!(
            !bytes
                .windows(marker.len())
                .any(|window| window == marker.as_bytes()),
            "plaintext found in the step transcript"
        );
    }
    // The observer decrypts the step transcript with the same passphrase.
    let sessions = otto_session::PassphraseSessionRepository::new(
        &workspace_name,
        zeroize::Zeroizing::new(PASSPHRASE.as_bytes().to_vec()),
    )
    .expect("passphrase repository");
    let observed = otto_runtime::workflow::observer::transcript_with(
        &db,
        &workspace_name,
        &run.id,
        "one",
        None,
        Some(&sessions),
    )
    .expect("read the step transcript")
    .expect("the step has an attempt");
    assert_eq!(
        observed.state,
        otto_runtime::workflow::observer::TranscriptState::Available
    );
    // The observer shows the step's replies, not its prompt.
    assert!(
        observed
            .entries
            .iter()
            .any(|entry| entry.text.contains(FIRST_REPLY)),
        "the decrypted step transcript lacks the step's reply"
    );
    let plaintext =
        otto_runtime::workflow::observer::transcript(&db, &workspace_name, &run.id, "one", None)
            .expect("read without a repository")
            .expect("the step has an attempt");
    assert_eq!(
        plaintext.state,
        otto_runtime::workflow::observer::TranscriptState::Missing
    );
}

#[test]
fn an_encrypted_transcript_killed_during_a_tool_call_reopens_like_plaintext() {
    use std::time::{Duration, Instant};
    let fixture = fixture_with(vec![
        tool_call_reply(
            "call-1",
            "run_process",
            r#"{"program":"make","args":["check"]}"#,
        ),
        text_reply(SECOND_REPLY),
    ]);
    let Fixture {
        home, workspace, ..
    } = &fixture;
    fs::write(
        workspace.join("Makefile"),
        "check:\n\t@echo ran >> ran.txt; exec sleep 30\n",
    )
    .unwrap();
    let mut child = command(home, workspace, Some(PASSPHRASE), None)
        .args(["--sandbox", "off", "--prompt", FIRST_PROMPT])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start isolated otto");
    let evidence = workspace.join("ran.txt");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !evidence.exists() {
        assert!(Instant::now() < deadline, "the bash command did not start");
        std::thread::sleep(Duration::from_millis(30));
    }
    // SIGKILL: the process writes nothing more, so the transcript ends with
    // an unanswered tool call inside an unfinished turn.
    child.kill().expect("kill otto");
    child.wait().expect("wait for the killed otto");

    let written = files(&home.join(".otto/sessions"));
    let path = written
        .keys()
        .find(|path| path.to_string_lossy().ends_with(".jsonl.ottoenc"))
        .expect("the encrypted transcript")
        .clone();
    // Cut the last frame short, as a kill during an append leaves it.
    let bytes = fs::read(&path).expect("read the transcript");
    fs::write(&path, &bytes[..bytes.len() - 3]).expect("cut the last frame");

    let resumed = command(home, workspace, Some(PASSPHRASE), Some(&path))
        .args(["--sandbox", "off", "--prompt", SECOND_PROMPT])
        .stdin(Stdio::null())
        .output()
        .expect("resume otto");
    assert_success(&resumed, SECOND_REPLY);
    let stderr = String::from_utf8_lossy(&resumed.stderr);
    assert!(
        stderr.contains("truncated incomplete final encrypted frame"),
        "{stderr}"
    );
    let torn = PathBuf::from(format!("{}.torn", path.display()));
    let saved = fs::read(&torn).expect("the removed bytes are kept");
    assert_eq!(
        saved,
        &bytes[bytes.len() - saved.len() - 3..bytes.len() - 3]
    );
    let requests = fixture.requests.lock().expect("read requests");
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1].contains("call-1")
            && requests[1].contains("Continue the interrupted turn from the transcript"),
        "the resumed request reports the interrupted turn and its tool call"
    );
    assert_eq!(
        fs::read_to_string(&evidence).expect("read evidence"),
        "ran\n",
        "the resume does not run the interrupted command again"
    );
    let transcript = fs::read(&path).expect("read the transcript");
    for marker in [FIRST_PROMPT, SECOND_PROMPT, SECOND_REPLY, PASSPHRASE] {
        for file in [&transcript, &saved] {
            assert!(
                !file
                    .windows(marker.len())
                    .any(|window| window == marker.as_bytes()),
                "plaintext found in the encrypted files"
            );
        }
    }
}

#[test]
fn an_encrypted_sub_agent_killed_during_a_tool_call_is_recovered_and_resumed() {
    use std::time::{Duration, Instant};
    const CHILD_PROMPT: &str = "synthetic child prompt marker";
    const RESUME_PROMPT: &str = "synthetic child resume prompt marker";
    let child_call = format!(r#"{{"prompt":"{CHILD_PROMPT}"}}"#);
    let resume_call = format!(r#"{{"resume":"t1","prompt":"{RESUME_PROMPT}"}}"#);
    let sleep = r#"{"program":"make","args":["check"]}"#;
    // The parent and child take the two process calls in either order.
    let mut replies = vec![
        tool_call_reply("call-agent", "agent", &child_call),
        tool_call_reply("call-1", "run_process", sleep),
        tool_call_reply("call-2", "run_process", sleep),
        tool_call_reply("call-resume", "agent", &resume_call),
    ];
    replies.extend((0..8).map(|_| text_reply(SECOND_REPLY)));
    let fixture = fixture_with(replies);
    let Fixture {
        home, workspace, ..
    } = &fixture;
    fs::write(
        workspace.join("Makefile"),
        "check:\n\t@echo ran >> ran.txt; exec sleep 30\n",
    )
    .unwrap();
    let mut child = command(home, workspace, Some(PASSPHRASE), None)
        .args(["--sandbox", "off", "--prompt", FIRST_PROMPT])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start isolated otto");
    let evidence = workspace.join("ran.txt");
    let deadline = Instant::now() + Duration::from_secs(30);
    while fs::read_to_string(&evidence).map_or(0, |text| text.lines().count()) < 2 {
        assert!(
            Instant::now() < deadline,
            "both bash commands did not start"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    child.kill().expect("kill otto");
    child.wait().expect("wait for the killed otto");

    let written = files(&home.join(".otto/sessions"));
    let mut transcripts: Vec<_> = written
        .keys()
        .filter(|path| path.to_string_lossy().ends_with(".jsonl.ottoenc"))
        .collect();
    transcripts.sort_by_key(|path| path.components().count());
    let [parent, sub_agent] = transcripts.as_slice() else {
        panic!("expected the session transcript and one sub-agent transcript");
    };

    let resumed = run_repl(
        home,
        workspace,
        Some(PASSPHRASE),
        Some(parent),
        SECOND_PROMPT,
    );
    assert_success(&resumed, SECOND_REPLY);
    let stderr = String::from_utf8_lossy(&resumed.stderr);
    for failure in ["unavailable", "failed to mark interrupted", "repair failed"] {
        assert!(!stderr.contains(failure), "{stderr}");
    }
    let requests = fixture.requests.lock().expect("read requests");
    assert!(
        requests
            .iter()
            .skip(4)
            .any(|body| body.contains(RESUME_PROMPT)),
        "the interrupted sub-agent task was not resumed"
    );
    drop(requests);
    assert_eq!(
        fs::read_to_string(&evidence).expect("read evidence"),
        "ran\nran\n",
        "no interrupted command ran again"
    );

    // The child transcript records the interruption and the resumed attempt.
    let sessions = otto_session::PassphraseSessionRepository::new(
        &workspace.to_string_lossy(),
        zeroize::Zeroizing::new(PASSPHRASE.as_bytes().to_vec()),
    )
    .expect("passphrase repository");
    let (entries, messages) =
        otto_session::SessionRepository::read_transcript(&sessions, sub_agent)
            .expect("read the sub-agent transcript");
    let custom = |kind: &str| {
        entries
            .iter()
            .filter_map(|entry| entry.custom.as_ref())
            .filter(|custom| custom.custom_type == kind)
            .filter_map(|custom| custom.data.as_ref().map(|data| data.get().to_owned()))
            .collect::<Vec<_>>()
    };
    assert!(
        custom("otto.task_result")
            .iter()
            .any(|data| data.contains("interrupted"))
    );
    assert!(
        custom("otto.task_attempt")
            .iter()
            .any(|data| data.contains("resumed"))
    );
    assert!(
        messages
            .iter()
            .any(|message| message.text().contains(RESUME_PROMPT))
    );
    let bytes = fs::read(sub_agent).expect("read the sub-agent transcript");
    for marker in [CHILD_PROMPT, RESUME_PROMPT, PASSPHRASE] {
        assert!(
            !bytes
                .windows(marker.len())
                .any(|window| window == marker.as_bytes()),
            "plaintext found in the sub-agent transcript"
        );
    }
}
