//! Token file paths and size limits, cancellation mapping, challenge
//! parsing, well-known URL construction and response size limits of the
//! OAuth module.

use super::*;

fn sample_token_file() -> TokenFile {
    TokenFile {
        access_token: "access-a".to_owned(),
        refresh_token: Some("refresh-a".to_owned()),
        expiry: None,
        client_id: "client-a".to_owned(),
        token_endpoint: "https://auth.example/token".to_owned(),
        resource: "https://mcp.example/mcp".to_owned(),
        scope: None,
    }
}

/// `json` followed by spaces up to `len` bytes; JSON parsers ignore the
/// trailing whitespace.
fn padded(json: &str, len: usize) -> String {
    assert!(json.len() <= len);
    format!("{json}{}", " ".repeat(len - json.len()))
}

#[test]
fn token_path_is_one_json_file_per_server_under_otto_auth_mcp() {
    assert_eq!(
        token_path(Path::new("/home/example"), "docs-server"),
        PathBuf::from("/home/example/.otto/auth/mcp/docs-server.json")
    );
}

#[test]
fn load_token_of_an_absent_file_is_none() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(load_token(&directory.path().join("absent.json")), Ok(None));
}

#[test]
fn load_token_of_an_unreadable_path_is_a_persistence_error() {
    // A directory exists, so the read fails with an error other than
    // `NotFound`.
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(
        load_token(directory.path()),
        Err(McpLoginError::Persistence)
    );
}

#[test]
fn load_token_accepts_a_file_of_exactly_the_size_limit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("server.json");
    let json = serde_json::to_string(&sample_token_file()).unwrap();
    std::fs::write(&path, padded(&json, auth::MAX_CREDENTIAL_FILE_BYTES)).unwrap();
    assert_eq!(load_token(&path), Ok(Some(sample_token_file())));
}

#[test]
fn load_token_rejects_a_file_one_byte_over_the_size_limit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("server.json");
    let json = serde_json::to_string(&sample_token_file()).unwrap();
    std::fs::write(&path, padded(&json, auth::MAX_CREDENTIAL_FILE_BYTES + 1)).unwrap();
    assert_eq!(load_token(&path), Err(McpLoginError::Persistence));
}

#[test]
fn logout_of_a_path_that_cannot_be_removed_is_a_persistence_error() {
    // `remove_file` on a directory fails with an error other than
    // `NotFound`.
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(logout(directory.path()), Err(McpLoginError::Persistence));
    assert!(directory.path().is_dir());
}

#[test]
fn map_callback_error_keeps_state_mismatch_and_cancellation() {
    use auth::login::LoginError;
    assert_eq!(
        map_callback_error(Ok("code-a".to_owned())),
        Ok("code-a".to_owned())
    );
    assert_eq!(
        map_callback_error(Err(LoginError::StateMismatch)),
        Err(McpLoginError::StateMismatch)
    );
    assert_eq!(
        map_callback_error(Err(LoginError::Cancelled)),
        Err(McpLoginError::Cancelled)
    );
    assert_eq!(
        map_callback_error(Err(LoginError::MissingCode)),
        Err(McpLoginError::CallbackServer)
    );
}

#[test]
fn parse_bearer_challenge_reads_resource_metadata_and_scope() {
    let challenge = parse_bearer_challenge(
        r#"Bearer realm="mcp", resource_metadata="https://mcp.example/meta", scope="mcp:tools mcp:read""#,
    );
    assert_eq!(
        challenge.resource_metadata.as_deref(),
        Some("https://mcp.example/meta")
    );
    assert_eq!(challenge.scope.as_deref(), Some("mcp:tools mcp:read"));
}

#[test]
fn well_known_candidates_for_a_root_url_have_no_path_suffix() {
    for base in ["https://mcp.example/", "https://mcp.example"] {
        let base = reqwest::Url::parse(base).unwrap();
        assert_eq!(
            well_known_candidates(&base, "oauth-protected-resource"),
            vec!["https://mcp.example/.well-known/oauth-protected-resource".to_owned()]
        );
    }
}

#[test]
fn well_known_candidates_for_a_path_url_try_the_suffixed_form_first() {
    let base = reqwest::Url::parse("https://mcp.example:8443/tenant/mcp").unwrap();
    assert_eq!(
        well_known_candidates(&base, "oauth-authorization-server"),
        vec![
            "https://mcp.example:8443/.well-known/oauth-authorization-server/tenant/mcp".to_owned(),
            "https://mcp.example:8443/.well-known/oauth-authorization-server".to_owned(),
        ]
    );
}

#[tokio::test]
async fn discovery_follows_a_same_origin_resource_metadata_url() {
    let (server, base) = spawn_self_aware(|base, request| match request.target.as_str() {
        "/mcp" => unauthorized_response(&format!(
            r#"Bearer resource_metadata="{base}/custom/prm", scope="mcp:tools""#
        )),
        "/custom/prm" => json_response(
            &json!({"resource": format!("{base}/mcp"), "authorization_servers": [base]})
                .to_string(),
        ),
        _ => status_response(404, "{}"),
    })
    .await;
    let client = auth::oauth::http_client().unwrap();
    let (metadata, scope) = discover_protected_resource(&client, &format!("{base}/mcp"))
        .await
        .unwrap();
    assert_eq!(metadata.resource, format!("{base}/mcp"));
    assert_eq!(metadata.authorization_servers, vec![base.clone()]);
    assert_eq!(scope.as_deref(), Some("mcp:tools"));
    let targets: Vec<String> = server.requests().into_iter().map(|r| r.target).collect();
    assert_eq!(targets, vec!["/mcp".to_owned(), "/custom/prm".to_owned()]);
}

#[tokio::test]
async fn login_cancelled_while_waiting_for_the_file_lock_is_cancelled() {
    let cancel = CancellationToken::new();
    let cancel_in_server = cancel.clone();
    let (server, _url) = spawn_self_aware(move |base, request| match request.target.as_str() {
        "/mcp" => unauthorized_response(&format!(
            r#"Bearer resource_metadata="{base}/.well-known/oauth-protected-resource/mcp""#
        )),
        "/.well-known/oauth-protected-resource/mcp" => json_response(
            &json!({"resource": format!("{base}/mcp"), "authorization_servers": [base]})
                .to_string(),
        ),
        "/.well-known/oauth-authorization-server" => json_response(
            &json!({
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
            })
            .to_string(),
        ),
        "/token" => {
            // Cancels after the post-callback check, so `login` sees the
            // cancellation only while it waits for the held file lock.
            cancel_in_server.cancel();
            json_response(&json!({"access_token": "tok"}).to_string())
        }
        _ => status_response(404, "{}"),
    })
    .await;

    let url = format!("{}/mcp", server.url);
    let directory = tempfile::tempdir().unwrap();
    let token_path = directory.path().join("server.json");
    let _held = auth::lock_credentials(&token_path, &CancellationToken::new(), None)
        .await
        .unwrap();
    let request = LoginRequest {
        server: "server",
        url: &url,
        client_id: Some("c"),
        scopes: &[],
        ports: &[0],
        token_path: &token_path,
    };
    let error = login(request, &cancel, browser("code", None, |_| {}).as_ref())
        .await
        .unwrap_err();
    assert_eq!(error, McpLoginError::Cancelled);
    assert!(!token_path.exists());
}

#[tokio::test(start_paused = true)]
async fn refresh_cancelled_while_waiting_for_the_file_lock_is_cancelled() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("server.json");
    save_token(&path, &sample_token_file()).unwrap();
    let _held = auth::lock_credentials(&path, &CancellationToken::new(), None)
        .await
        .unwrap();

    let store = Arc::new(TokenStore::new(path.clone()));
    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let store = Arc::clone(&store);
        let cancel = cancel.clone();
        async move { store.refresh("access-a", &cancel).await }
    });
    // The paused clock advances only while every task is idle, so the
    // refresh task is already polling the held lock when this returns.
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel.cancel();
    assert_eq!(task.await.unwrap(), Err(CallError::Cancelled));
}

const TOKEN_JSON: &str = r#"{"access_token":"tok"}"#;

async fn serve(body: String) -> testserver::Server {
    testserver::spawn(move |_req| json_response(&body)).await
}

#[tokio::test]
async fn fetch_json_accepts_exactly_the_size_limit_and_rejects_one_byte_more() {
    let client = auth::oauth::http_client().unwrap();
    let at_limit = serve(padded(TOKEN_JSON, auth::MAX_CREDENTIAL_FILE_BYTES)).await;
    assert_eq!(
        fetch_json::<serde_json::Value>(&client, &at_limit.url).await,
        Ok(json!({"access_token": "tok"}))
    );
    let over = serve(padded(TOKEN_JSON, auth::MAX_CREDENTIAL_FILE_BYTES + 1)).await;
    assert_eq!(
        fetch_json::<serde_json::Value>(&client, &over.url).await,
        Err(())
    );
}

#[tokio::test]
async fn post_json_accepts_exactly_the_size_limit_and_rejects_one_byte_more() {
    let client = auth::oauth::http_client().unwrap();
    let at_limit = serve(padded(TOKEN_JSON, auth::MAX_CREDENTIAL_FILE_BYTES)).await;
    assert_eq!(
        post_json::<serde_json::Value>(&client, &at_limit.url, &json!({})).await,
        Ok(json!({"access_token": "tok"}))
    );
    let over = serve(padded(TOKEN_JSON, auth::MAX_CREDENTIAL_FILE_BYTES + 1)).await;
    assert_eq!(
        post_json::<serde_json::Value>(&client, &over.url, &json!({})).await,
        Err(())
    );
}

#[tokio::test]
async fn post_token_accepts_exactly_the_size_limit_and_rejects_one_byte_more() {
    let client = auth::oauth::http_client().unwrap();
    let at_limit = serve(padded(TOKEN_JSON, auth::MAX_CREDENTIAL_FILE_BYTES)).await;
    match post_token(&client, &at_limit.url, &[]).await {
        Ok(token) => assert_eq!(token.access_token, "tok"),
        Err(()) => panic!("a body of exactly the size limit must be accepted"),
    }
    let over = serve(padded(TOKEN_JSON, auth::MAX_CREDENTIAL_FILE_BYTES + 1)).await;
    assert!(matches!(post_token(&client, &over.url, &[]).await, Err(())));
}

#[tokio::test]
async fn post_token_sets_an_expiry_only_for_a_positive_expires_in() {
    // Mirrors `otto_auth::oauth::post_token`: zero and negative
    // `expires_in` leave no expiry.
    let client = auth::oauth::http_client().unwrap();
    for expires_in in [0i64, -30] {
        let server = serve(format!(
            r#"{{"access_token":"tok","expires_in":{expires_in}}}"#
        ))
        .await;
        let Ok(token) = post_token(&client, &server.url, &[]).await else {
            panic!("expires_in {expires_in}: token response rejected");
        };
        assert_eq!(token.expiry, None, "expires_in {expires_in}");
    }
    let before = Utc::now().fixed_offset();
    let server = serve(r#"{"access_token":"tok","expires_in":1}"#.to_owned()).await;
    let Ok(token) = post_token(&client, &server.url, &[]).await else {
        panic!("expires_in 1: token response rejected");
    };
    let expiry = token.expiry.expect("a positive expires_in sets an expiry");
    assert!(expiry >= before + chrono::TimeDelta::seconds(1));
    assert!(expiry <= Utc::now().fixed_offset() + chrono::TimeDelta::seconds(1));
}
