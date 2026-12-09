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
