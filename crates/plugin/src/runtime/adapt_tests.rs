//! Tests of `confined_path` and `adapt_server`.
use super::*;
use otto_config::PluginBindings;
use std::fs;

/// A canonical package root and data directory in one temporary directory.
struct Dirs {
    _temp: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
    outside: PathBuf,
}

fn dirs() -> Dirs {
    let temp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(temp.path()).unwrap();
    for name in ["root", "data", "outside"] {
        fs::create_dir(base.join(name)).unwrap();
    }
    fs::write(base.join("root/server.sh"), "").unwrap();
    fs::create_dir(base.join("root/bin")).unwrap();
    fs::write(base.join("outside/server.sh"), "").unwrap();
    Dirs {
        root: base.join("root"),
        data: base.join("data"),
        outside: base.join("outside"),
        _temp: temp,
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

const NOT_DECLARED: &str = "cwd must be package-relative or rooted in PLUGIN_ROOT/PLUGIN_DATA";

#[test]
fn confined_path_accepts_portable_placeholders_in_every_format() {
    let d = dirs();
    for legacy in [false, true] {
        assert_eq!(
            confined_path("${PLUGIN_DATA}", &d.root, &d.data, legacy),
            Ok(text(&d.data)),
            "legacy={legacy}"
        );
        assert_eq!(
            confined_path("${PLUGIN_ROOT}", &d.root, &d.data, legacy),
            Ok(text(&d.root)),
            "legacy={legacy}"
        );
    }
}

#[test]
fn confined_path_accepts_legacy_placeholders_only_in_legacy_packages() {
    let d = dirs();
    let cases = [
        ("${CLAUDE_PLUGIN_DATA}", &d.data),
        ("${CLAUDE_PLUGIN_ROOT}", &d.root),
        ("${CODEX_PLUGIN_ROOT}", &d.root),
        ("${CLAUDE_PLUGIN_ROOT}/bin", &d.root.join("bin")),
        ("${CODEX_PLUGIN_ROOT}/bin", &d.root.join("bin")),
    ];
    for (raw, expected) in cases {
        assert_eq!(
            confined_path(raw, &d.root, &d.data, true),
            Ok(text(expected)),
            "{raw}"
        );
        assert_eq!(
            confined_path(raw, &d.root, &d.data, false),
            Err(NOT_DECLARED.into()),
            "{raw}"
        );
    }
}

#[test]
fn confined_path_rejects_an_undeclared_absolute_directory() {
    let d = dirs();
    for legacy in [false, true] {
        assert_eq!(
            confined_path(&text(&d.outside), &d.root, &d.data, legacy),
            Err(NOT_DECLARED.into()),
            "legacy={legacy}"
        );
    }
}

fn adapt(server: &Server, d: &Dirs, legacy: bool, file: &File) -> Result<McpServerRuntime, String> {
    let environment = HashMap::from([("HOST_VALUE".into(), "fixture-host-value".into())]);
    adapt_server(
        server,
        "p_test",
        "example:tools",
        &d.root,
        &d.data,
        legacy,
        file,
        &environment,
    )
    .map(|(runtime, _)| runtime)
}

fn stdio(command: &str) -> Server {
    Server {
        kind: "stdio".into(),
        command: Some(command.into()),
        ..Server::default()
    }
}

fn http(url: &str) -> Server {
    Server {
        kind: "streamable-http".into(),
        url: Some(url.into()),
        ..Server::default()
    }
}

fn command_of(runtime: &McpServerRuntime) -> &str {
    let McpTransport::Stdio { command, .. } = &runtime.transport else {
        panic!("stdio")
    };
    command
}

#[test]
fn stdio_server_rejects_each_http_field_alone() {
    let d = dirs();
    let url = Server {
        url: Some("https://example.test/mcp".into()),
        ..stdio("sh")
    };
    let headers = Server {
        headers: Some([("X-Fixture".into(), "value".into())].into()),
        ..stdio("sh")
    };
    for server in [url, headers] {
        assert_eq!(
            adapt(&server, &d, false, &File::default()),
            Err("HTTP fields are not valid for stdio".into())
        );
    }
}

#[test]
fn package_relative_command_must_be_a_file_inside_the_root() {
    let d = dirs();
    assert_eq!(
        adapt(&stdio("./server.sh"), &d, false, &File::default())
            .as_ref()
            .map(command_of),
        Ok(text(&d.root.join("server.sh")).as_str())
    );
    std::os::unix::fs::symlink(d.outside.join("server.sh"), d.root.join("link.sh")).unwrap();
    for command in ["./bin", "./link.sh"] {
        assert_eq!(
            adapt(&stdio(command), &d, false, &File::default()),
            Err("package command escapes plugin root".into()),
            "{command}"
        );
    }
}

#[test]
fn legacy_root_commands_resolve_to_files_inside_the_root() {
    let d = dirs();
    for command in [
        "${CLAUDE_PLUGIN_ROOT}/server.sh",
        "${CODEX_PLUGIN_ROOT}/server.sh",
    ] {
        assert_eq!(
            adapt(&stdio(command), &d, true, &File::default())
                .as_ref()
                .map(command_of),
            Ok(text(&d.root.join("server.sh")).as_str()),
            "{command}"
        );
    }
    for command in [
        "${CLAUDE_PLUGIN_ROOT}/bin",
        "${CODEX_PLUGIN_ROOT}/../outside/server.sh",
    ] {
        assert_eq!(
            adapt(&stdio(command), &d, true, &File::default()),
            Err("legacy command escapes plugin root".into()),
            "{command}"
        );
    }
}

#[test]
fn stdio_environment_keys_must_be_nonempty_without_equals_or_nul() {
    let d = dirs();
    for key in ["", "A=B", "A\0B", "PLUGIN_DATA"] {
        let server = Server {
            env: Some([(key.into(), "value".into())].into()),
            ..stdio("sh")
        };
        assert_eq!(
            adapt(&server, &d, false, &File::default()),
            Err("invalid or reserved MCP environment key".into()),
            "{key:?}"
        );
    }
}

#[test]
fn http_server_rejects_each_stdio_field_alone() {
    let d = dirs();
    let base = http("https://example.test/mcp");
    for server in [
        Server {
            command: Some("sh".into()),
            ..base.clone()
        },
        Server {
            args: Some(Vec::new()),
            ..base.clone()
        },
        Server {
            env: Some(BTreeMap::new()),
            ..base.clone()
        },
        Server {
            cwd: Some("${PLUGIN_ROOT}".into()),
            ..base.clone()
        },
    ] {
        assert_eq!(
            adapt(&server, &d, false, &File::default()),
            Err("stdio fields are not valid for HTTP".into())
        );
    }
}

#[test]
fn plain_http_is_accepted_only_for_loopback_hosts() {
    let d = dirs();
    for url in [
        "http://127.0.0.1:8080/mcp",
        "http://localhost:8080/mcp",
        "http://[::1]:8080/mcp",
    ] {
        assert_eq!(
            adapt(&http(url), &d, false, &File::default()),
            Ok(McpServerRuntime {
                name: "p_test".into(),
                enabled: true,
                transport: McpTransport::Http {
                    url: url.into(),
                    headers: Vec::new(),
                    auth: McpAuth::None,
                    oauth_client_id: None,
                    oauth_scopes: Vec::new(),
                },
                secrets: Vec::new(),
            }),
            "{url}"
        );
    }
    assert_eq!(
        adapt(
            &http("http://example.test/mcp"),
            &d,
            false,
            &File::default()
        ),
        Err("MCP URL requires HTTPS except for loopback".into())
    );
}

#[test]
fn http_url_rejects_user_password_and_fragment_each_alone() {
    let d = dirs();
    for url in [
        "https://fixture-user@example.test/mcp",
        "https://:fixture-password@example.test/mcp",
        "https://example.test/mcp#section",
    ] {
        assert_eq!(
            adapt(&http(url), &d, false, &File::default()),
            Err("MCP URL must not contain credentials or fragments".into()),
            "{url}"
        );
    }
}

fn bound(binding: PluginBindings) -> File {
    let mut file = File::default();
    file.plugins
        .bindings
        .insert("example:tools".into(), binding);
    file
}

#[test]
fn http_binding_carries_auth_client_id_and_scopes() {
    let d = dirs();
    let file = bound(PluginBindings {
        auth: Some("oauth".into()),
        oauth_client_id: Some("fixture-client".into()),
        oauth_scopes: Some(vec!["read".into(), "write".into()]),
        ..Default::default()
    });
    let runtime = adapt(&http("https://example.test/mcp"), &d, false, &file).unwrap();
    assert_eq!(
        runtime.transport,
        McpTransport::Http {
            url: "https://example.test/mcp".into(),
            headers: Vec::new(),
            auth: McpAuth::OAuth,
            oauth_client_id: Some("fixture-client".into()),
            oauth_scopes: vec!["read".into(), "write".into()],
        }
    );
    let file = bound(PluginBindings {
        auth: Some("oauth".into()),
        ..Default::default()
    });
    let runtime = adapt(&http("https://example.test/mcp"), &d, false, &file).unwrap();
    let McpTransport::Http { auth, .. } = runtime.transport else {
        panic!("HTTP")
    };
    assert_eq!(auth, McpAuth::OAuth);
}

#[test]
fn stdio_binding_cannot_override_either_reserved_variable() {
    let d = dirs();
    for key in ["PLUGIN_ROOT", "PLUGIN_DATA"] {
        let file = bound(PluginBindings {
            env: Some([(key.into(), "${HOST_VALUE}".into())].into()),
            ..Default::default()
        });
        assert_eq!(
            adapt(&stdio("sh"), &d, false, &file),
            Err("bindings cannot override reserved plugin environment".into()),
            "{key}"
        );
    }
}
