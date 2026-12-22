use super::*;

/// Writes `[mcp.servers.<name>]` config at the default path under `home`
/// and returns `home`'s environment lookup for [`run`].
fn config_with_server(home: &Path, name: &str, body: &str) -> HashMap<String, String> {
    let directory = home.join(".config").join("otto");
    std::fs::create_dir_all(&directory).expect("config dir");
    std::fs::write(
        directory.join("config.toml"),
        format!("[mcp.servers.{name}]\n{body}\n"),
    )
    .expect("write config");
    HashMap::from([("HOME".to_string(), home.to_string_lossy().into_owned())])
}

/// Runs `otto mcp ...` and returns its exit code, stdout and stderr.
async fn mcp(args: &[&str], lookup: &HashMap<String, String>) -> (i32, String, String) {
    let arguments: Vec<String> = args.iter().map(|value| value.to_string()).collect();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = run(
        &arguments,
        &mut stdout,
        &mut stderr,
        lookup,
        &CancellationToken::new(),
    )
    .await;
    (
        code,
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    )
}

#[tokio::test]
async fn wrong_argument_counts_and_subcommands_report_usage() {
    let home = tempfile::tempdir().expect("home");
    let lookup = HashMap::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);
    for args in [
        vec![],
        vec!["login"],
        vec!["bogus", "docs"],
        vec!["login", "a", "b"],
    ] {
        let (code, _, stderr) = mcp(&args, &lookup).await;
        assert_ne!(code, 0, "{args:?}");
        assert!(stderr.contains(USAGE), "{args:?} -> {stderr}");
    }
}

#[tokio::test]
async fn logging_in_to_an_unknown_server_reports_it() {
    let home = tempfile::tempdir().expect("home");
    let lookup = config_with_server(
        home.path(),
        "docs",
        "transport = \"stdio\"\ncommand = \"true\"\n",
    );

    let (code, _, stderr) = mcp(&["login", "ghost"], &lookup).await;
    assert_ne!(code, 0);
    assert!(stderr.contains("unknown MCP server: ghost"), "{stderr}");
}

#[tokio::test]
async fn logging_in_to_a_stdio_server_is_rejected() {
    let home = tempfile::tempdir().expect("home");
    let lookup = config_with_server(
        home.path(),
        "shell",
        "transport = \"stdio\"\ncommand = \"true\"\n",
    );

    let (code, _, stderr) = mcp(&["login", "shell"], &lookup).await;
    assert_ne!(code, 0);
    assert!(
        stderr
            .contains("shell is a stdio server; MCP login only applies to HTTP servers with OAuth"),
        "{stderr}"
    );
}

#[tokio::test]
async fn logging_in_to_a_non_oauth_http_server_is_rejected() {
    let home = tempfile::tempdir().expect("home");
    let lookup = config_with_server(
        home.path(),
        "docs",
        "transport = \"http\"\nurl = \"https://mcp.example.com\"\n",
    );

    let (code, _, stderr) = mcp(&["login", "docs"], &lookup).await;
    assert_ne!(code, 0);
    assert!(
        stderr.contains("docs does not use OAuth; no login is required"),
        "{stderr}"
    );
}

#[tokio::test]
async fn logging_out_removes_the_stored_token() {
    let home = tempfile::tempdir().expect("home");
    let lookup = config_with_server(
        home.path(),
        "docs",
        "transport = \"http\"\nurl = \"https://mcp.example.com\"\nauth = \"oauth\"\n",
    );
    let token_path = otto_mcp::oauth::token_path(home.path(), "docs");
    std::fs::create_dir_all(token_path.parent().expect("parent")).expect("token dir");
    std::fs::write(&token_path, b"{}").expect("write token");

    let (code, stdout, stderr) = mcp(&["logout", "docs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert!(stdout.contains("logged out of docs"), "{stdout}");
    assert!(!token_path.exists());
}

#[tokio::test]
async fn logging_out_without_a_stored_token_says_so() {
    let home = tempfile::tempdir().expect("home");
    let lookup = config_with_server(
        home.path(),
        "docs",
        "transport = \"http\"\nurl = \"https://mcp.example.com\"\nauth = \"oauth\"\n",
    );

    let (code, stdout, stderr) = mcp(&["logout", "docs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert!(stdout.contains("no token stored for docs"), "{stdout}");
}

#[tokio::test]
async fn add_stdio_server_creates_config_without_literal_secret() {
    let home = tempfile::tempdir().expect("home");
    let lookup = HashMap::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);

    let (code, stdout, stderr) = mcp(
        &[
            "add",
            "github",
            "--transport",
            "stdio",
            "--command",
            "npx",
            "--arg",
            "-y",
            "--arg",
            "@modelcontextprotocol/server-github",
            "--env",
            "GITHUB_TOKEN=GITHUB_TOKEN",
        ],
        &lookup,
    )
    .await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert!(stdout.contains("added MCP server github"), "{stdout}");
    assert!(stdout.contains("restart Otto"), "{stdout}");

    let path = home.path().join(".config/otto/config.toml");
    let text = std::fs::read_to_string(path).expect("config");
    assert!(text.contains("[mcp.servers.github]"), "{text}");
    assert!(text.contains("transport = \"stdio\""), "{text}");
    assert!(text.contains("command = \"npx\""), "{text}");
    assert!(
        text.contains("args = [\"-y\", \"@modelcontextprotocol/server-github\"]"),
        "{text}"
    );
    assert!(
        text.contains("GITHUB_TOKEN = \"${GITHUB_TOKEN}\""),
        "{text}"
    );
}

#[tokio::test]
async fn add_http_oauth_server_and_list_it() {
    let home = tempfile::tempdir().expect("home");
    let lookup = HashMap::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);

    let (code, stdout, stderr) = mcp(
        &[
            "add",
            "docs",
            "--transport",
            "http",
            "--url",
            "https://mcp.example.com/mcp",
            "--auth",
            "oauth",
            "--scope",
            "mcp:tools",
        ],
        &lookup,
    )
    .await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert!(stdout.contains("run 'otto mcp login docs'"), "{stdout}");

    let (code, stdout, stderr) = mcp(&["list"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert!(stdout.contains("docs\thttp\tenabled\toauth"), "{stdout}");

    let text =
        std::fs::read_to_string(home.path().join(".config/otto/config.toml")).expect("config");
    assert!(text.contains("auth = \"oauth\""), "{text}");
    assert!(text.contains("oauth_scopes = [\"mcp:tools\"]"), "{text}");
}

#[tokio::test]
async fn lists_a_plugin_http_server_without_authentication() {
    let fixture = otto_plugin::plugin_package::Fixture::new();
    let source = fixture.package("example");
    fixture.mcp(
        &source,
        serde_json::json!({
            "remote": {"type": "streamable-http", "url": "https://example.test/mcp"}
        }),
    );
    fixture.install(&source);

    let (code, stdout, stderr) = mcp(&["list"], &fixture.env()).await;
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.lines().any(|line| {
            line.starts_with("example:remote (") && line.ends_with(")\thttp\tdisabled\tnone")
        }),
        "{stdout}"
    );
}

#[test]
fn mcp_add_preserves_explicit_transport_options() {
    let add = |args: &[&str]| {
        let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        server_from_add(parse_add(&args).unwrap())
    };
    let stdio = add(&[
        "add",
        "local",
        "--command",
        "fixture-server",
        "--transport",
        "stdio",
        "--cwd",
        "fixtures",
    ]);
    assert_eq!(stdio.cwd.as_deref(), Some("fixtures"));

    let http = add(&[
        "add",
        "remote",
        "--transport",
        "http",
        "--url",
        "https://example.test/mcp",
        "--header",
        "X-Fixture=example",
        "--auth",
        "oauth",
        "--oauth-client-id",
        "fixture-client",
    ]);
    assert_eq!(http.url.as_deref(), Some("https://example.test/mcp"));
    assert_eq!(
        http.headers.unwrap().get("X-Fixture").map(String::as_str),
        Some("example")
    );
    assert_eq!(http.oauth_client_id.as_deref(), Some("fixture-client"));
}

#[test]
fn writing_refuses_a_config_that_changed_since_it_was_read() {
    let home = tempfile::tempdir().expect("home");
    let lookup = config_with_server(
        home.path(),
        "docs",
        "transport = \"http\"\nurl = \"https://mcp.example.com\"\n",
    );
    let (path, _, original) = load_editable_config(&lookup).expect("load");

    let concurrent = "default_model = \"p/written by another otto\"\n";
    std::fs::write(&path, concurrent).expect("concurrent write");

    let error = write_edited_config(&path, &original, |text| {
        otto_config::edit::remove_table(text, &["mcp", "servers", "docs"])
    })
    .expect_err("stale write");

    assert!(error.contains("changed on disk"), "{error}");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), concurrent);
}

#[tokio::test]
async fn remove_enable_and_disable_update_existing_server() {
    let home = tempfile::tempdir().expect("home");
    let lookup = config_with_server(
        home.path(),
        "docs",
        "transport = \"http\"\nurl = \"https://mcp.example.com\"\n",
    );

    let (code, stdout, stderr) = mcp(&["disable", "docs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert!(stdout.contains("disabled MCP server docs"), "{stdout}");
    let text =
        std::fs::read_to_string(home.path().join(".config/otto/config.toml")).expect("config");
    assert!(text.contains("enabled = false"), "{text}");

    let (code, stdout, stderr) = mcp(&["enable", "docs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert!(stdout.contains("enabled MCP server docs"), "{stdout}");
    let text =
        std::fs::read_to_string(home.path().join(".config/otto/config.toml")).expect("config");
    assert!(text.contains("enabled = true"), "{text}");

    let (code, stdout, stderr) = mcp(&["remove", "docs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert!(stdout.contains("removed MCP server docs"), "{stdout}");
    let text =
        std::fs::read_to_string(home.path().join(".config/otto/config.toml")).expect("config");
    assert!(!text.contains("mcp.servers.docs"), "{text}");
}

#[tokio::test]
async fn edits_keep_every_other_byte_of_the_file() {
    let home = tempfile::tempdir().expect("home");
    let directory = home.path().join(".config").join("otto");
    std::fs::create_dir_all(&directory).expect("config dir");
    let path = directory.join("config.toml");
    let original = "# my config\ndefault_model = \"p/a\"\n\n# \
        servers\n[mcp.servers.docs]\ntransport = \"http\" # remote\nurl = \
        \"https://mcp.example.com\"\n\n# providers\n[providers.a]\ntype = \
        \"chatgpt\"\n";
    std::fs::write(&path, original).expect("write config");
    let lookup = HashMap::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);
    let read = || std::fs::read_to_string(&path).expect("config");

    let (code, _, stderr) = mcp(&["disable", "docs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    let disabled = original.replace(
        "url = \"https://mcp.example.com\"\n",
        "url = \"https://mcp.example.com\"\nenabled = false\n",
    );
    assert_eq!(read(), disabled);

    let (code, _, stderr) = mcp(&["enable", "docs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    let enabled = disabled.replace("enabled = false", "enabled = true");
    assert_eq!(read(), enabled);

    let (code, _, stderr) = mcp(
        &["add", "fs", "--transport", "stdio", "--command", "true"],
        &lookup,
    )
    .await;
    assert_eq!(code, 0, "stderr = {stderr}");
    let added = read();
    assert!(added.starts_with(&enabled), "{added}");
    assert!(
        otto_config::parse(&added)
            .expect("parse")
            .mcp
            .servers
            .contains_key("fs"),
        "{added}"
    );

    let (code, _, stderr) = mcp(&["remove", "fs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert_eq!(read(), enabled);

    let (code, _, stderr) = mcp(&["remove", "docs"], &lookup).await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert_eq!(
        read(),
        "# my config\ndefault_model = \"p/a\"\n\n# servers\n\n# providers\n[providers.a]\ntype = \"chatgpt\"\n"
    );
}

#[tokio::test]
async fn add_rejects_existing_server_and_bad_names() {
    let home = tempfile::tempdir().expect("home");
    let lookup = config_with_server(
        home.path(),
        "docs",
        "transport = \"http\"\nurl = \"https://mcp.example.com\"\n",
    );

    let (code, _, stderr) = mcp(
        &[
            "add",
            "docs",
            "--transport",
            "http",
            "--url",
            "https://other.example.com/mcp",
        ],
        &lookup,
    )
    .await;
    assert_ne!(code, 0);
    assert!(
        stderr.contains("MCP server already exists: docs"),
        "{stderr}"
    );

    let (code, _, stderr) = mcp(
        &[
            "add",
            "bad.name",
            "--transport",
            "stdio",
            "--command",
            "true",
        ],
        &lookup,
    )
    .await;
    assert_ne!(code, 0);
    assert!(stderr.contains("invalid MCP server name"), "{stderr}");
}

#[tokio::test]
async fn add_reports_a_missing_command_or_url() {
    let home = tempfile::tempdir().expect("home");
    let lookup = HashMap::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);
    for (transport, message) in [
        ("stdio", "--command is required for stdio MCP servers"),
        ("http", "--url is required for HTTP MCP servers"),
    ] {
        let (code, stdout, stderr) = mcp(&["add", "docs", "--transport", transport], &lookup).await;
        assert_ne!(code, 0, "{transport}");
        assert!(stdout.is_empty(), "{transport} -> {stdout}");
        assert!(stderr.contains(message), "{transport} -> {stderr}");
    }
    assert!(!home.path().join(".config/otto/config.toml").exists());
}

#[tokio::test]
async fn add_http_server_without_oauth_omits_the_login_hint() {
    let home = tempfile::tempdir().expect("home");
    let lookup = HashMap::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);

    let (code, stdout, stderr) = mcp(
        &[
            "add",
            "team_docs-1",
            "--transport",
            "http",
            "--url",
            "https://mcp.example.com/mcp",
        ],
        &lookup,
    )
    .await;
    assert_eq!(code, 0, "stderr = {stderr}");
    assert_eq!(
        stdout,
        "added MCP server team_docs-1; restart Otto to connect it\n"
    );
}

#[test]
fn an_unreadable_config_is_not_treated_as_missing() {
    let home = tempfile::tempdir().expect("home");
    let path = home.path().join(".config/otto/config.toml");
    std::fs::create_dir_all(&path).expect("directory at the config path");
    let lookup = HashMap::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);

    let error = load_editable_config(&lookup).expect_err("unreadable config");
    assert_eq!(
        error,
        "load config: configuration is invalid or unavailable"
    );
}

#[tokio::test]
async fn login_finds_a_plugin_server_by_its_logical_name_only() {
    let fixture = otto_plugin::plugin_package::Fixture::new();
    let package = fixture.package("example");
    fixture.mcp(
        &package,
        serde_json::json!({"tools": {"type": "stdio", "command": "sh"}}),
    );
    fixture.install(&package);
    let lookup = fixture.env();

    let (code, _, stderr) = mcp(&["login", "example:tools"], &lookup).await;
    assert_eq!(code, 1);
    assert!(stderr.contains("is a stdio server"), "{stderr}");

    let (code, _, stderr) = mcp(&["login", "example:other"], &lookup).await;
    assert_eq!(code, 1);
    assert!(
        stderr.contains("unknown MCP server: example:other"),
        "{stderr}"
    );
}
