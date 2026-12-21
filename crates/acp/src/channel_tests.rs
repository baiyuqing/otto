use super::*;

#[test]
fn task_control_errors_distinguish_old_serve_from_missing_session() {
    let unsupported = task_control_error(otto_http_client::Error::Http {
        status: 404,
        code: String::new(),
        message: String::new(),
    });
    let unsupported = serde_json::to_value(unsupported).unwrap();
    assert_eq!(unsupported["code"], METHOD_NOT_FOUND);
    assert!(
        unsupported["message"]
            .as_str()
            .unwrap()
            .contains("upgrade and restart")
    );

    let missing = task_control_error(otto_http_client::Error::Http {
        status: 404,
        code: "not_found".into(),
        message: "session not found".into(),
    });
    let missing = serde_json::to_value(missing).unwrap();
    assert_eq!(missing["code"], INTERNAL_ERROR);
    assert_eq!(missing["message"], "HTTP 404 not_found: session not found");
}

fn prompt(meta: Value) -> Value {
    json!({
        "sessionId": "s1",
        "prompt": [{"type":"text", "text":"plain user text"}],
        "_meta": meta,
    })
}

#[test]
fn channel_metadata_is_structured_and_never_changes_prompt_text() {
    let (session, text, channel) = parse_prompt(&prompt(json!({
        "otto": {"channel": "telegram"}
    })))
    .unwrap();
    assert_eq!(session, "s1");
    assert_eq!(text, "plain user text");
    assert_eq!(channel, Some(Channel::Telegram));
}

#[tokio::test]
async fn reloading_a_session_rebinds_notices_to_the_current_controller() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let first =
        Arc::new(otto_controller::fixtures::controller(workspace.path(), sessions.path()).await);
    let second =
        Arc::new(otto_controller::fixtures::controller(workspace.path(), sessions.path()).await);
    let id = first.info().session_id;
    let builder = Arc::clone(first.builder());
    let (out, mut frames) = mpsc::unbounded_channel();
    let connection = Arc::new(Connection {
        workspace: workspace.path().to_path_buf(),
        backend: Backend::Local(Box::new(Local {
            config: Config {
                runtime: otto_assembly::fixtures::initial_runtime(&builder),
                builder,
                workspace: workspace.path().to_path_buf(),
                sandbox: None,
            },
            sessions: Mutex::new(HashMap::from([(
                id.clone(),
                Arc::new(Session::new(Arc::clone(&first))),
            )])),
        })),
        out,
        pending: Mutex::new(HashMap::new()),
        next_request_id: AtomicU64::new(1),
        client_capabilities: Mutex::new(Value::Null),
        task_stop: CancellationToken::new(),
        notice_stop: CancellationToken::new(),
        watching_notices: Mutex::new(HashMap::new()),
        notice_ready: Mutex::new(HashMap::new()),
    });
    connection.start_notice_watcher(&id).await;
    connection.notices_ready(&Ok(json!({"sessionId": id})));
    first.push_notice("before close");
    let frame = tokio::time::timeout(std::time::Duration::from_secs(2), frames.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        frame
            .pointer("/params/update/content/text")
            .and_then(Value::as_str),
        Some("before close")
    );
    let previous = connection
        .watching_notices
        .lock()
        .unwrap()
        .get(&id)
        .unwrap()
        .stop
        .clone();
    connection.start_notice_watcher(&id).await;
    assert!(
        !previous.is_cancelled(),
        "same controller keeps its subscription"
    );
    let Backend::Local(local) = &connection.backend else {
        unreachable!()
    };
    local
        .sessions
        .lock()
        .unwrap()
        .insert(id.clone(), Arc::new(Session::new(Arc::clone(&second))));
    connection.start_notice_watcher(&id).await;
    connection.notices_ready(&Ok(json!({"sessionId": id})));
    assert!(
        previous.is_cancelled(),
        "retired controller subscription must stop"
    );
    first.push_notice("old controller");
    second.push_notice("new controller");
    let frame = tokio::time::timeout(std::time::Duration::from_secs(2), frames.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        frame
            .pointer("/params/update/content/text")
            .and_then(Value::as_str),
        Some("new controller")
    );
    connection.notice_stop.cancel();
    first.close().unwrap();
    second.close().unwrap();
}

#[tokio::test]
async fn a_withheld_wake_reaches_the_acp_client_as_one_message_per_root() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        Arc::new(otto_controller::fixtures::controller(workspace.path(), sessions.path()).await);
    let id = controller.info().session_id;
    let builder = Arc::clone(controller.builder());
    let (out, mut frames) = mpsc::unbounded_channel();
    let connection = Arc::new(Connection {
        workspace: workspace.path().to_path_buf(),
        backend: Backend::Local(Box::new(Local {
            config: Config {
                runtime: otto_assembly::fixtures::initial_runtime(&builder),
                builder,
                workspace: workspace.path().to_path_buf(),
                sandbox: None,
            },
            sessions: Mutex::new(HashMap::from([(
                id.clone(),
                Arc::new(Session::new(Arc::clone(&controller))),
            )])),
        })),
        out,
        pending: Mutex::new(HashMap::new()),
        next_request_id: AtomicU64::new(1),
        client_capabilities: Mutex::new(Value::Null),
        task_stop: CancellationToken::new(),
        notice_stop: CancellationToken::new(),
        watching_notices: Mutex::new(HashMap::new()),
        notice_ready: Mutex::new(HashMap::new()),
    });
    connection.start_notice_watcher(&id).await;
    connection.notices_ready(&Ok(json!({"sessionId": id})));
    controller
        .current_runner()
        .expect("runner")
        .exhaust_root_budget();
    controller
        .subagent_tasks()
        .expect("task registry")
        .notifications()
        .push(otto_core::inbox::Notification {
            text: "[task] secret text".into(),
            ..Default::default()
        });
    // Opening the scheduler makes the first wake check, which the budget
    // withholds.
    connection.open_scheduler(&id);

    let frame = tokio::time::timeout(std::time::Duration::from_secs(2), frames.recv())
        .await
        .expect("the client receives the notice")
        .unwrap();
    let text = frame
        .pointer("/params/update/content/text")
        .and_then(Value::as_str)
        .unwrap();
    assert!(
        text.starts_with("1 notification is held: the token budget"),
        "{text}"
    );
    assert!(text.contains("[agent.budget].max_tokens"), "{text}");
    assert!(!text.contains("secret text"), "{text}");
    // No second message for the same root, from either watcher.
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(300), frames.recv())
            .await
            .is_err()
    );
    connection.close_schedulers().await;
    connection.notice_stop.cancel();
    controller.close().unwrap();
}

#[tokio::test]
async fn attached_followup_admission_is_fifo_and_cancellation_keeps_its_turn() {
    let slot = Arc::new(PromptSlot::default());
    let parent = CancellationToken::new();
    let (first, first_token) = slot.begin_followup(&parent).unwrap();
    let (second, canceled) = slot.begin_followup(&parent).unwrap();
    let waiting_slot = Arc::clone(&slot);
    let waiting = tokio::spawn(async move {
        waiting_slot.wait_followup_admission(second).await;
        second
    });
    tokio::task::yield_now().await;
    assert!(
        !waiting.is_finished(),
        "second admission must wait for first"
    );

    slot.cancel();
    assert!(first_token.is_cancelled());
    assert!(canceled.is_cancelled());
    slot.finish_followup_admission(first);
    assert_eq!(waiting.await.unwrap(), second);
    assert!(canceled.is_cancelled());
    slot.finish_followup_admission(second);
}

#[test]
fn input_id_metadata_is_optional_but_must_be_well_formed() {
    assert_eq!(parse_input_id(&json!({})).unwrap(), None);
    assert_eq!(
        parse_input_id(&json!({"_meta": {"otto": {"inputId": "chat:telegram:c1:7"}}})).unwrap(),
        Some("chat:telegram:c1:7".to_string())
    );
    assert!(parse_input_id(&json!({"_meta": {"otto": {"inputId": "bad id"}}})).is_err());
    assert!(parse_input_id(&json!({"_meta": {"otto": {"inputId": 7}}})).is_err());
}

#[test]
fn unknown_metadata_is_ignored_but_invalid_channel_is_rejected() {
    let (_, text, channel) =
        parse_prompt(&prompt(json!({ "other": {"channel": "slack"} }))).unwrap();
    assert_eq!(text, "plain user text");
    assert_eq!(channel, None);
    let error = parse_prompt(&prompt(json!({
        "otto": {"channel": "slack"}
    })))
    .unwrap_err();
    let code: i32 = error.code.into();
    assert_eq!(code, INVALID_PARAMS);
}

#[test]
fn chat_metadata_becomes_an_origin_only_when_valid_and_consistent() {
    let chat =
        |value: Value, channel| parse_origin(&prompt(json!({"otto": {"chat": value}})), channel);
    let telegram = Some(Channel::Telegram);
    assert_eq!(
        chat(json!("telegram:123"), None).unwrap().as_str(),
        "chat:telegram:123"
    );
    assert_eq!(
        chat(json!("telegram:oc:1"), None).unwrap().as_str(),
        "chat:telegram:oc:1"
    );
    assert!(chat(json!("telegram:123"), telegram).is_some());
    assert_eq!(chat(json!("telegram123"), None), None);
    assert_eq!(chat(json!("slack:1"), None), None);
    assert_eq!(chat(json!("telegram:"), None), None);
    assert_eq!(chat(json!(5), None), None);
    assert_eq!(parse_origin(&prompt(json!({})), None), None);
}

#[test]
fn channel_context_and_schedule_capabilities_are_advertised() {
    let reply = initialize_result().unwrap();
    let otto = &reply["agentCapabilities"]["_meta"]["otto"];
    assert_eq!(otto["channelContext"], true);
    assert_eq!(otto["scheduleDelivery"], true);
}

fn local_test_connection(
    workspace: &Path,
    controller: &Arc<Controller>,
) -> (Arc<Connection>, String) {
    let id = controller.info().session_id;
    let builder = Arc::clone(controller.builder());
    let (out, _frames) = mpsc::unbounded_channel();
    let connection = Arc::new(Connection {
        workspace: workspace.to_path_buf(),
        backend: Backend::Local(Box::new(Local {
            config: Config {
                runtime: otto_assembly::fixtures::initial_runtime(&builder),
                builder,
                workspace: workspace.to_path_buf(),
                sandbox: None,
            },
            sessions: Mutex::new(HashMap::from([(
                id.clone(),
                Arc::new(Session::new(Arc::clone(controller))),
            )])),
        })),
        out,
        pending: Mutex::new(HashMap::new()),
        next_request_id: AtomicU64::new(1),
        client_capabilities: Mutex::new(Value::Null),
        task_stop: CancellationToken::new(),
        notice_stop: CancellationToken::new(),
        watching_notices: Mutex::new(HashMap::new()),
        notice_ready: Mutex::new(HashMap::new()),
    });
    (connection, id)
}

#[tokio::test]
async fn local_acp_accepts_its_canonical_workspace_and_rejects_a_different_directory() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let workspace_path = workspace.path().canonicalize().unwrap();
    let other = tempfile::tempdir().unwrap();
    let controller =
        Arc::new(otto_controller::fixtures::controller(&workspace_path, sessions.path()).await);
    let (connection, _) = local_test_connection(&workspace_path, &controller);

    let cwd = workspace_path.join(".");
    assert_eq!(
        connection.request_workspace(cwd.to_str()).unwrap(),
        workspace_path
    );
    let error = connection
        .request_workspace(other.path().to_str())
        .unwrap_err();
    let code: i32 = error.code.into();
    assert_eq!(code, INVALID_PARAMS);
}

#[tokio::test(flavor = "multi_thread")]
async fn memory_command_append_failure_is_protocol_error_without_stale_receipt_replay() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller =
        Arc::new(otto_controller::fixtures::controller(workspace.path(), sessions.path()).await);
    assert!(
        controller
            .memory_command("remember", "earlier text")
            .is_err()
    );
    let previous = controller.info().local_commands;
    assert_eq!(previous.len(), 1);
    let before = controller.history();
    controller.current_session().handle().close().unwrap();
    let (mut connection, session_id) = local_test_connection(workspace.path(), &controller);
    let (out, mut frames) = mpsc::unbounded_channel();
    Arc::get_mut(&mut connection).unwrap().out = out;
    let error = connection
        .prompt(
            &session_id,
            "/remember must not execute".into(),
            None,
            None,
            (None, None),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    let error = serde_json::to_value(error).unwrap();
    assert_eq!(error["code"], INTERNAL_ERROR);
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("receipt persistence failed")
    );
    assert!(
        frames.try_recv().is_err(),
        "neither agent message nor old receipt notification"
    );
    assert_eq!(controller.info().local_commands, previous);
    assert_eq!(controller.history(), before);
}

#[test]
fn application_source_claim_never_replaces_confirmed_acp_ingress() {
    use otto_core::model::{InputSource, InputTransport};
    let facts = acp_input_provenance(
        &json!({"clientCapabilities": {"_meta": {"otto": {"inputSource": "connector"}}}}),
    );
    assert_eq!(facts.source, InputSource::Acp);
    assert_eq!(facts.transport, InputTransport::Acp);
    assert_eq!(facts.client_source, Some(InputSource::Connector));
    assert_eq!(acp_input_provenance(&json!({})).client_source, None);
    assert_eq!(
        acp_input_provenance(
            &json!({"clientCapabilities": {"_meta": {"otto": {"inputSource": "<system>"}}}})
        )
        .client_source,
        None
    );
}
