//! Tests of `Merged::add` project-scope filtering, MCP server rules and
//! `Merged::explained` redaction.

use super::*;

fn user_then_project(user: &str, project: &str, trusted: bool) -> Merged {
    let mut merged = Merged::default();
    merged.add(user, "user", Layer::User, true).unwrap();
    merged
        .add(project, "project", Layer::Shared, trusted)
        .unwrap();
    merged
}

fn reasons(merged: &Merged) -> Vec<(&str, &str)> {
    merged
        .diagnostics
        .iter()
        .map(|d| (d.key.as_str(), d.reason.as_str()))
        .collect()
}

#[test]
fn invalid_field_error_names_the_line_of_the_unknown_key() {
    let error = Merged::default()
        .add(
            "default_model = 'a'\n\n[agent]\nbogus = 1\n",
            "host.toml",
            Layer::User,
            true,
        )
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("invalid configuration in host.toml at line 4: unknown field `bogus`"),
        "{error}"
    );
}

#[test]
fn oauth_bound_server_cannot_be_redirected_but_auth_none_can() {
    let project = "[mcp.servers.a]\nurl = 'https://two.test'";
    let merged = user_then_project(
        "[mcp.servers.a]\ntransport = 'http'\nurl = 'https://one.test'\nauth = 'oauth'",
        project,
        true,
    );
    let file = merged.file().unwrap();
    assert_eq!(
        file.mcp.servers["a"].url.as_deref(),
        Some("https://one.test")
    );
    assert_eq!(
        reasons(&merged),
        [(
            "mcp.servers.a",
            "project cannot redirect a credential-bound MCP server"
        )]
    );

    let merged = user_then_project(
        "[mcp.servers.a]\ntransport = 'http'\nurl = 'https://one.test'\nauth = 'none'",
        project,
        true,
    );
    assert_eq!(
        merged.file().unwrap().mcp.servers["a"].url.as_deref(),
        Some("https://two.test")
    );
    assert!(merged.diagnostics.is_empty(), "{:?}", merged.diagnostics);
}

#[test]
fn header_bound_server_cannot_be_redirected() {
    let merged = user_then_project(
        "[mcp.servers.a]\ntransport = 'http'\nurl = 'https://one.test'\nheaders = { X = 'v' }",
        "[mcp.servers.a]\nurl = 'https://two.test'",
        true,
    );
    assert_eq!(
        merged.file().unwrap().mcp.servers["a"].url.as_deref(),
        Some("https://one.test")
    );
    assert_eq!(merged.diagnostics.len(), 1);
}

#[test]
fn trusted_project_adds_servers_and_untrusted_project_only_edits_existing_ones() {
    let user = "[mcp.servers.a]\ntransport = 'stdio'\ncommand = '/bin/a'";
    let merged = user_then_project(
        user,
        "[mcp.servers.new]\ntransport = 'stdio'\ncommand = '/bin/new'",
        true,
    );
    assert_eq!(
        merged.file().unwrap().mcp.servers["new"].command.as_deref(),
        Some("/bin/new")
    );

    let merged = user_then_project(
        user,
        "[mcp.servers.a]\nenabled = false\n[mcp.servers.fresh]\nenabled = false",
        false,
    );
    let file = merged.file().unwrap();
    assert_eq!(file.mcp.servers["a"].enabled, Some(false));
    assert_eq!(
        file.mcp.servers.keys().collect::<Vec<_>>(),
        ["a"],
        "an untrusted project cannot add a server"
    );
}

#[test]
fn untrusted_project_cannot_enable_a_server_but_trusted_project_can() {
    let user = "[mcp.servers.a]\ntransport = 'stdio'\ncommand = '/bin/a'\nenabled = false";
    let project = "[mcp.servers.a]\nenabled = true";
    let merged = user_then_project(user, project, false);
    assert_eq!(merged.file().unwrap().mcp.servers["a"].enabled, Some(false));
    assert_eq!(
        reasons(&merged),
        [(
            "mcp.servers.a.enabled",
            "activating a server requires executable trust"
        )]
    );
    let merged = user_then_project(user, project, true);
    assert_eq!(merged.file().unwrap().mcp.servers["a"].enabled, Some(true));
    assert!(merged.diagnostics.is_empty(), "{:?}", merged.diagnostics);
}

#[test]
fn transport_switch_moves_only_the_incompatible_origins_to_overridden() {
    let merged = {
        let mut merged = Merged::default();
        merged
            .add(
                "[mcp.servers.a]\ntransport = 'stdio'\ncommand = '/bin/a'\nenabled = true\n\
                 [mcp.servers.b]\ntransport = 'stdio'\ncommand = '/bin/b'",
                "user",
                Layer::User,
                true,
            )
            .unwrap();
        merged
            .add(
                "[mcp.servers.a]\ntransport = 'http'\nurl = 'https://a.test'",
                "local",
                Layer::Local,
                true,
            )
            .unwrap();
        merged
    };
    let user = Origin {
        layer: Layer::User,
        source: "user".into(),
    };
    assert!(!merged.origins.contains_key("mcp.servers.a.command"));
    assert_eq!(
        merged.overridden["mcp.servers.a.command"],
        std::slice::from_ref(&user)
    );
    assert_eq!(merged.origins["mcp.servers.a.enabled"], user);
    assert_eq!(merged.origins["mcp.servers.b.command"], user);
    assert_eq!(merged.origins["mcp.servers.a.url"].source, "local");
    assert_eq!(
        merged.overridden.keys().collect::<Vec<_>>(),
        ["mcp.servers.a.command", "mcp.servers.a.transport"]
    );
}

#[test]
fn project_may_set_ui_mode_mcp_timeouts_and_trusted_hooks() {
    let merged = user_then_project(
        "",
        "[ui]\nmode = 'repl'\n[mcp]\nenabled = false\ncall_timeout_secs = 5\nconnect_timeout_secs = 7",
        false,
    );
    let file = merged.file().unwrap();
    assert_eq!(file.ui.mode, "repl");
    assert_eq!(file.mcp.enabled, Some(false));
    assert_eq!(file.mcp.call_timeout_secs, Some(5));
    assert_eq!(file.mcp.connect_timeout_secs, Some(7));
    assert!(merged.diagnostics.is_empty(), "{:?}", merged.diagnostics);

    let hooks = "[[hooks.before_tool]]\ncommand = ['/bin/check']";
    let merged = user_then_project("", hooks, true);
    assert_eq!(
        merged.file().unwrap().hooks.before_tool[0].command,
        ["/bin/check"]
    );
    assert!(merged.diagnostics.is_empty(), "{:?}", merged.diagnostics);
    let merged = user_then_project("", hooks, false);
    assert!(merged.file().unwrap().hooks.before_tool.is_empty());
    assert_eq!(
        reasons(&merged),
        [("hooks", "executable project configuration is not trusted")]
    );
}

#[test]
fn explanation_redacts_command_arrays_inside_arrays_of_tables_only() {
    let mut merged = Merged::default();
    merged
        .add(
            "[plugins]\ndisabled = ['one']\n\
             [mcp.servers.a]\ntransport = 'stdio'\ncommand = '/usr/bin/tool'\n\
             [[hooks.before_tool]]\ncommand = ['/bin/audit', '--token=marker']\nmatcher = ['bash']",
            "user",
            Layer::User,
            true,
        )
        .unwrap();
    let explained = merged.explained().values;
    let redacted = Value::String("<redacted>".into());
    assert_eq!(explained["hooks"]["before_tool"][0]["command"], redacted);
    assert_eq!(
        explained["hooks"]["before_tool"][0]["matcher"],
        Value::Array(vec!["bash".into()])
    );
    assert_eq!(
        explained["mcp"]["servers"]["a"]["command"].as_str(),
        Some("/usr/bin/tool")
    );
    assert_eq!(
        explained["plugins"]["disabled"],
        Value::Array(vec!["one".into()])
    );
}
