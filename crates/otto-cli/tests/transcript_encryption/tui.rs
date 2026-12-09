use super::*;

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
fn encrypted_tui_forks_into_a_new_encrypted_transcript() {
    use binary_harness::pty::{
        spawn, wait_for_raw_bytes, wait_for_screen_text, wait_for_screen_text_gone, wait_until,
    };

    let fixture = fixture_with(vec![
        text_reply(FIRST_REPLY),
        text_reply(SECOND_REPLY),
        text_reply(THIRD_REPLY),
    ]);
    let Fixture {
        home, workspace, ..
    } = &fixture;
    let session_root = home.join(".otto/sessions");
    let created = run_repl(home, workspace, Some(PASSPHRASE), None, FIRST_PROMPT);
    assert_success(&created, FIRST_REPLY);
    let before = files(&session_root);
    let source = only_transcript(&before).0.to_path_buf();
    let continued = run_repl(
        home,
        workspace,
        Some(PASSPHRASE),
        Some(&source),
        SECOND_PROMPT,
    );
    assert_success(&continued, SECOND_REPLY);
    let source_bytes = fs::read(&source).expect("read the source transcript");

    let mut command = command(home, workspace, Some(PASSPHRASE), Some(&source));
    binary_harness::rex_title::configure(&mut command, home);
    let (mut master, mut child, shared) = spawn(command);
    wait_for_screen_text(&shared, "❯");
    master.write_all(b"/fork\r").expect("open the fork picker");
    wait_for_screen_text(&shared, "Fork session before a prompt");
    // The picker opens before its rows load; Enter on an empty list does nothing.
    wait_for_screen_text_gone(&shared, "Loading…");
    // Fork points are listed newest first: fork before the second prompt.
    master.write_all(b"\r").expect("select the second prompt");
    wait_for_screen_text(&shared, "Forked: ");
    // The editor holds the prompt the fork stopped before; send it as is.
    master.write_all(b"\r").expect("submit the prompt");
    wait_for_screen_text(&shared, THIRD_REPLY);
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

    assert_eq!(
        fs::read(&source).expect("read the source transcript"),
        source_bytes,
        "the fork only reads its source"
    );
    let after = files(&session_root);
    let added: Vec<_> = after
        .iter()
        .filter(|(path, bytes)| bytes.is_some() && !before.contains_key(*path))
        .collect();
    let [(fork, Some(fork_bytes))] = added.as_slice() else {
        panic!("expected the fork to add one file");
    };
    assert!(fork.to_string_lossy().ends_with(".jsonl.ottoenc"));
    for (_, bytes) in after
        .iter()
        .filter(|(path, _)| path.to_string_lossy().ends_with(".jsonl.ottoenc"))
    {
        let bytes = bytes.as_deref().expect("transcript bytes");
        for marker in [FIRST_PROMPT, SECOND_PROMPT, THIRD_REPLY, PASSPHRASE] {
            assert!(
                !bytes
                    .windows(marker.len())
                    .any(|window| window == marker.as_bytes()),
                "plaintext found in an encrypted transcript"
            );
        }
    }
    assert!(fork_bytes.starts_with(b"OTTOENC-DRAFT\0\x02\0"));
    // The fork holds the first turn only.
    let requests = fixture.requests.lock().expect("read requests");
    let last = requests.last().expect("the forked session's request");
    assert!(last.contains(FIRST_REPLY) && last.contains(SECOND_PROMPT));
    assert!(
        !last.contains(SECOND_REPLY),
        "the fork kept the second turn"
    );
}
