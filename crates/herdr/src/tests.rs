use super::*;

fn environment(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn config_requires_the_whole_herdr_environment() {
    let complete = environment(&[
        ("HERDR_ENV", "1"),
        ("HERDR_PANE_ID", "w1:p1"),
        ("HERDR_SOCKET_PATH", "/tmp/herdr.sock"),
    ]);
    assert_eq!(
        Config::from_environment(&complete),
        Some(Config {
            pane_id: "w1:p1".to_owned(),
            socket_path: PathBuf::from("/tmp/herdr.sock"),
        })
    );

    for missing in ["HERDR_ENV", "HERDR_PANE_ID", "HERDR_SOCKET_PATH"] {
        let mut pairs = complete.clone();
        pairs.remove(missing);
        assert!(
            Config::from_environment(&pairs).is_none(),
            "missing {missing} must not enable reporting"
        );
    }

    let mut outside = complete.clone();
    outside.insert("HERDR_ENV".to_owned(), "0".to_owned());
    assert!(Config::from_environment(&outside).is_none());

    let mut blank = complete;
    blank.insert("HERDR_PANE_ID".to_owned(), "   ".to_owned());
    assert!(Config::from_environment(&blank).is_none());
}

#[test]
fn state_names_match_the_herdr_schema() {
    assert_eq!(State::Working.as_str(), "working");
    assert_eq!(State::Blocked.as_str(), "blocked");
    assert_eq!(State::Idle.as_str(), "idle");
}

#[test]
fn unchanged_state_is_not_reported_twice() {
    let last = Mutex::new(None);
    let working = (State::Working, None);
    assert!(state_changed(&last, &working));
    assert!(!state_changed(&last, &working));
    assert!(state_changed(
        &last,
        &(State::Blocked, Some("Run rm -rf".into()))
    ));
    assert!(state_changed(
        &last,
        &(State::Blocked, Some("Run make".into()))
    ));
    assert!(state_changed(&last, &working));
}

#[test]
fn only_human_pending_approvals_block_herdr() {
    let mut request = ApprovalRequest {
        options: vec![],
        schema_version: 1,
        id: "a1".into(),
        revision: 1,
        kind: otto_core::approval::Kind::Authorization,
        authority: otto_core::approval::Authority::Bounded,
        scope: otto_core::approval::Scope {
            workspace: "/work".into(),
            session_id: "session".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: otto_core::approval::Subject {
            tool_call_id: "call".into(),
            source: "sandbox".into(),
            id: "effect".into(),
            version: "1".into(),
            details: "details".into(),
        },
        title: "  Run make  ".into(),
        reason: String::new(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state: otto_core::approval::State::Pending,
        decision: None,
        application: otto_core::approval::ApplicationState::NotRequired,
        application_error: String::new(),
        review: Some(otto_core::approval::ReviewMetadata {
            status: otto_core::approval::ReviewStatus::Reviewing,
            assessment: None,
            settings_revision: 1,
            evidence_digest: "evidence".into(),
            policy_digest: "policy".into(),
        }),
    };

    assert_eq!(approval_state(&request, false), None);
    request.review.as_mut().unwrap().status = otto_core::approval::ReviewStatus::HumanRequired;
    assert_eq!(
        approval_state(&request, false),
        Some((State::Blocked, Some("Run make".into())))
    );
    request.state = otto_core::approval::State::Approved;
    assert_eq!(approval_state(&request, true), Some((State::Working, None)));
    assert_eq!(approval_state(&request, false), None);
}

#[test]
fn agent_report_matches_the_socket_schema() {
    let params = report_agent_params("w1:p1", "blocked", Some("Run rm -rf build"), 7);
    assert_eq!(params["pane_id"], "w1:p1");
    assert_eq!(params["source"], SOURCE);
    assert_eq!(params["agent"], AGENT);
    assert_eq!(params["state"], "blocked");
    assert_eq!(params["message"], "Run rm -rf build");
    assert_eq!(params["seq"], 7);

    let quiet = report_agent_params("w1:p1", "idle", None, 8);
    assert!(quiet.get("message").is_none());
    assert_eq!(quiet["state"], "idle");
}

#[test]
fn session_report_carries_the_resume_command() {
    let session = SessionRef {
        id: "s-1".to_owned(),
        path: "/home/me/.otto/sessions/s-1.jsonl".to_owned(),
    };
    let params = report_agent_session_params("w1:p1", &session, 9);
    assert_eq!(params["pane_id"], "w1:p1");
    assert_eq!(params["agent_session_id"], "s-1");
    assert_eq!(params["agent_session_path"], session.path);
    assert_eq!(
        params["resume_argv"],
        json!(["otto", "--resume", "/home/me/.otto/sessions/s-1.jsonl"])
    );
}

#[test]
fn a_session_without_ids_is_not_reported() {
    let empty = SessionRef {
        id: String::new(),
        path: "/tmp/s.jsonl".to_owned(),
    };
    assert!(empty.is_empty());
    assert!(
        !SessionRef {
            id: "s".into(),
            path: "/tmp/s.jsonl".into()
        }
        .is_empty()
    );
}

#[test]
fn the_decorator_forwards_every_event() {
    let session = SessionRef {
        id: "s-1".to_owned(),
        path: "/tmp/s-1.jsonl".to_owned(),
    };
    let mut seen: Vec<&'static str> = Vec::new();
    {
        let mut record = |event: Event| seen.push(event.name());
        let mut sink = observing(
            &mut record as &mut (dyn FnMut(Event) + Send),
            None,
            &session,
        );
        sink(Event::AgentStarted);
        sink(Event::AgentFinished);
    }
    assert_eq!(seen, ["agent_started", "agent_finished"]);
}

#[test]
fn metadata_report_matches_the_socket_schema() {
    let metadata = Metadata {
        model: "claude-sonnet-5-5".to_owned(),
        approval: Some(ApprovalMode::Manual),
    };
    let params = report_metadata_params("w1:p1", &metadata, 11);
    assert_eq!(
        params,
        json!({
            "pane_id": "w1:p1",
            "source": SOURCE,
            "agent": AGENT,
            "seq": 11,
            "state_labels": { "blocked": "needs approval" },
            "tokens": { "model": "claude-sonnet-5-5", "approval": "manual" },
        })
    );
    for absent in ["title", "display_agent", "ttl_ms", "clear_title"] {
        assert!(params.get(absent).is_none(), "{absent} is not sent");
    }
}

#[test]
fn metadata_tokens_use_the_serialized_approval_names() {
    for (mode, name) in [
        (ApprovalMode::Manual, "manual"),
        (ApprovalMode::Auto, "auto"),
        (ApprovalMode::Yolo, "yolo"),
    ] {
        let params = report_metadata_params(
            "w1:p1",
            &Metadata {
                model: "m".to_owned(),
                approval: Some(mode),
            },
            1,
        );
        assert_eq!(params["tokens"]["approval"], name);
    }
}

#[test]
fn invalid_token_values_clear_the_token() {
    assert_eq!(token_value("  local/big  "), Some("local/big"));
    assert_eq!(token_value(&"a".repeat(64)), Some("a".repeat(64).as_str()));
    assert_eq!(token_value(&"a".repeat(65)), None);
    assert_eq!(
        token_value(&"é".repeat(64)).map(|v| v.chars().count()),
        Some(64)
    );
    assert_eq!(token_value(""), None);
    assert_eq!(token_value("   "), None);
    assert_eq!(token_value("two\nlines"), None);
    assert_eq!(token_value("tab\there"), None);
    assert_eq!(token_value("esc\u{1b}[31m"), None);

    let params = report_metadata_params(
        "w1:p1",
        &Metadata {
            model: "bad\nmodel".to_owned(),
            approval: Some(ApprovalMode::Auto),
        },
        2,
    );
    assert_eq!(
        params["tokens"],
        json!({ "model": null, "approval": "auto" })
    );

    let none = report_metadata_params(
        "w1:p1",
        &Metadata {
            model: String::new(),
            approval: None,
        },
        3,
    );
    assert_eq!(
        none["tokens"],
        json!({ "model": null, "approval": null }),
        "absent values clear both tokens"
    );
    assert_eq!(none["state_labels"], json!({ "blocked": "needs approval" }));
}

#[test]
fn token_keys_match_the_herdr_pattern() {
    for key in [TOKEN_MODEL, TOKEN_APPROVAL] {
        assert!((1..=32).contains(&key.len()));
        assert!(
            key.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        );
    }
}
