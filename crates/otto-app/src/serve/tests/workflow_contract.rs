//! Exercise the workflow summary wire contract without a network listener.
use super::*;

#[tokio::test]
async fn client_reads_live_workflow_definition_summaries() {
    let workspace = tempfile::tempdir().unwrap();
    let root = canonical_directory(workspace.path()).unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let definitions = root.join(".otto/workflows");
    std::fs::create_dir_all(&definitions).unwrap();
    std::fs::write(definitions.join("review.toml"),
        "version=1\ndescription='Review changes'\n[[steps]]\nid='gate'\nkind='approval'\nprompt='Ready?'\n").unwrap();
    let (factory, _) = factory_over(&root, sessions.path());
    let server = Server::new(Options {
        factory: Arc::new(factory),
        info: Info::default(),
        config_path: PathBuf::new(),
        token: String::new(),
        remote_listener: false,
        logger: Some(discard_logger()),
        schedule: None,
        session_idle_timeout: None,
        max_open_sessions: None,
        event_sync_interval: std::time::Duration::ZERO,
        event_retention: None,
    });
    let client = otto_http_client::Client::in_process(server.socket_router());
    let session = client.open_session(None, None).await.unwrap();
    let result = client.workflow_definitions(&session).await.unwrap();
    assert_eq!(result.definitions.len(), 1);
    assert_eq!(result.definitions[0].name, "review");
    assert_eq!(result.definitions[0].description, "Review changes");
    assert_eq!(result.diagnostic_count, 0);
    server.close().await.unwrap();
}
