//! Relays in different admitted workspaces of one `otto serve`, and memory
//! review through a relay.

use super::*;

/// Two relays open sessions in two admitted workspaces. Each session reads
/// its own workspace's files and model, histories stay apart, a session is
/// loaded only with its own workspace, and an unadmitted cwd is refused.
#[test]
fn relays_select_admitted_workspaces_without_crossing_history_or_tools() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let workspace_path = std::fs::canonicalize(workspace.path()).unwrap();
    let other = tempfile::tempdir().unwrap();
    let other_path = std::fs::canonicalize(other.path()).unwrap();
    std::fs::write(workspace_path.join("marker.txt"), "ONLY_A_MARKER").unwrap();
    std::fs::write(other_path.join("marker.txt"), "ONLY_B_MARKER").unwrap();
    std::fs::create_dir(other_path.join(".otto")).unwrap();
    std::fs::write(
        other_path.join(".otto/config.toml"),
        "default_model = \"test/workspace-b-model\"\n[providers.test.models.workspace-b-model]\n",
    )
    .unwrap();
    let (base_url, requests) = provider_with(vec![
        tool_call_reply("a", "read", r#"{"path":"marker.txt"}"#),
        text_reply("A done"),
        tool_call_reply("b", "read", r#"{"path":"marker.txt"}"#),
        text_reply("B done"),
        text_reply("concurrent"),
        text_reply("concurrent"),
    ]);
    configure(home.path(), &base_url, None);
    let serve = Serve::start(home.path(), &workspace_path, "off");
    let register = json!({"path": other_path, "trust": true}).to_string();
    let (status, body) = http(&serve.socket, "POST", "/v1/workspaces", Some(&register));
    assert_eq!(status, 201, "{body}");

    let mut a = Client::attach(home.path(), &workspace_path, Some(&serve.socket));
    let mut b = Client::attach(home.path(), &workspace_path, Some(&serve.socket));
    a.initialize();
    b.initialize();
    let id_a = a.new_session(&workspace_path);
    let id_b = b.new_session(&other_path);
    let (_, info) = http(&serve.socket, "GET", &format!("/v1/sessions/{id_b}"), None);
    let info: Value = serde_json::from_str(&info).unwrap();
    assert_eq!(info["workspace"], other_path.to_string_lossy().as_ref());
    assert_eq!(info["model"], "workspace-b-model");

    for (client, id, text) in [(&mut a, &id_a, "read A"), (&mut b, &id_b, "read B")] {
        let (_, reply) = client.call("session/prompt", prompt(id, text));
        assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
    }
    {
        let requests = requests.lock().unwrap();
        assert!(requests[1].contains("ONLY_A_MARKER") && !requests[1].contains("ONLY_B_MARKER"));
        assert!(requests[3].contains("ONLY_B_MARKER") && !requests[3].contains("ONLY_A_MARKER"));
    }

    // Both sessions run a turn at the same time.
    let left = a.start("session/prompt", prompt(&id_a, "only A followup"));
    let right = b.start("session/prompt", prompt(&id_b, "only B followup"));
    let (_, left) = a.finish(left, &mut |frame| panic!("unexpected request: {frame}"));
    let (_, right) = b.finish(right, &mut |frame| panic!("unexpected request: {frame}"));
    assert_eq!(left["result"]["stopReason"], "end_turn", "{left}");
    assert_eq!(right["result"]["stopReason"], "end_turn", "{right}");
    for (id, own, absent) in [
        (&id_a, "only A followup", "only B followup"),
        (&id_b, "only B followup", "only A followup"),
    ] {
        let (_, history) = http(
            &serve.socket,
            "GET",
            &format!("/v1/sessions/{id}/history"),
            None,
        );
        assert!(
            history.contains(own) && !history.contains(absent),
            "{history}"
        );
    }

    let (_, mismatch) = b.load_session(&other_path, &id_a);
    assert!(mismatch.get("error").is_some(), "{mismatch}");
    let (_, loaded) = a.load_session(&other_path, &id_b);
    assert_eq!(loaded["result"]["sessionId"], json!(id_b), "{loaded}");
    let (_, listed) = a.call("session/list", json!({"cwd": other_path}));
    let rows = listed["result"]["sessions"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["sessionId"] == json!(id_b)));
    assert!(!rows.iter().any(|row| row["sessionId"] == json!(id_a)));
    let (_, default_list) = a.call("session/list", json!({}));
    assert!(
        default_list["result"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["sessionId"] == json!(id_a))
    );
    let untrusted = tempfile::tempdir().unwrap();
    let untrusted_path = std::fs::canonicalize(untrusted.path()).unwrap();
    let (_, rejected) = a.call(
        "session/new",
        json!({"cwd": untrusted_path, "mcpServers": []}),
    );
    assert!(rejected.get("error").is_some(), "{rejected}");
    assert_eq!(a.close(), Some(0));
    assert_eq!(b.close(), Some(0));
}
