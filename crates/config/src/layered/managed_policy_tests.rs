//! Tests of the `ManagedPolicy` checks: `apply`, `runtime`, `sandbox` and `mcp`.

use super::*;
use crate::resolve::Runtime;
use crate::{SandboxDriverMode, SandboxNetworkMode, SandboxSettings};
use std::time::Duration;

fn policy(text: &str) -> ManagedPolicy {
    toml::from_str(text).unwrap()
}

fn apply_error(policy_text: &str, user: &str) -> Option<String> {
    let mut merged = Merged::default();
    merged.add(user, "user", Layer::User, true).unwrap();
    policy(policy_text)
        .apply(&mut merged, "managed")
        .err()
        .map(|error| error.to_string())
}

fn runtime_error(policy_text: &str, runtime: &Runtime) -> Option<String> {
    policy(policy_text)
        .runtime(runtime)
        .err()
        .map(|error| error.to_string())
}

fn sandbox_error(policy_text: &str, settings: &SandboxSettings) -> Option<String> {
    policy(policy_text)
        .sandbox(settings)
        .err()
        .map(|error| error.to_string())
}

fn mcp_error(policy_text: &str, config: &str) -> Option<String> {
    policy(policy_text)
        .mcp(&crate::parse(config).unwrap())
        .err()
        .map(|error| error.to_string())
}

#[test]
fn managed_mcp_commands_must_be_absolute_paths_without_parent_segments_or_bindings() {
    assert_eq!(
        apply_error("allowed_mcp_commands = ['/usr/bin/tool']", ""),
        None
    );
    for command in ["/usr/../bin/tool", "/opt/${HOME}/tool", "tool"] {
        assert_eq!(
            apply_error(&format!("allowed_mcp_commands = ['{command}']"), "").as_deref(),
            Some("managed MCP commands must be absolute administrator-controlled paths"),
            "{command}"
        );
    }
}

#[test]
fn ceilings_accept_known_positive_keys_and_values_up_to_the_ceiling() {
    let policy_text = "[ceilings]\n'agent.compaction.reserve_tokens' = 100";
    assert_eq!(apply_error(policy_text, ""), None);
    assert_eq!(
        apply_error(policy_text, "[agent.compaction]\nreserve_tokens = 100"),
        None
    );
    assert_eq!(
        apply_error(policy_text, "[agent.compaction]\nreserve_tokens = 101").as_deref(),
        Some("managed policy ceiling exceeded: agent.compaction.reserve_tokens")
    );
    for invalid in [
        "'agent.unknown' = 5",
        "'agent.max_output_bytes' = 0",
        "'agent.max_output_bytes' = -1",
    ] {
        assert_eq!(
            apply_error(&format!("[ceilings]\n{invalid}"), "").as_deref(),
            Some("invalid managed ceiling"),
            "{invalid}"
        );
    }
}

#[test]
fn forced_shell_timeout_must_be_positive_and_equal_to_the_runtime_value() {
    let at = |secs| Runtime {
        shell_timeout: Duration::from_secs(secs),
        ..Default::default()
    };
    let forced = "[force.agent]\nshell_timeout = '30s'";
    assert_eq!(runtime_error(forced, &at(30)), None);
    assert_eq!(
        runtime_error(forced, &at(10)).as_deref(),
        Some("shell timeout is forced by managed policy")
    );
    assert_eq!(
        runtime_error("[force.agent]\nshell_timeout = '0s'", &at(0)).as_deref(),
        Some("shell timeout is forced by managed policy")
    );
}

#[test]
fn workspace_credential_variable_is_checked_only_for_a_set_claude_binding() {
    let policy_text = "allowed_credential_variables = ['SAFE', 'WS']";
    let runtime = |provider_type: &str, workspace: &str| Runtime {
        provider_type: provider_type.into(),
        api_key_env: "SAFE".into(),
        workspace_id_env: workspace.into(),
        ..Default::default()
    };
    assert_eq!(runtime_error(policy_text, &runtime("claude", "WS")), None);
    assert_eq!(runtime_error(policy_text, &runtime("claude", "")), None);
    assert_eq!(
        runtime_error(policy_text, &runtime("openai-compatible", "OTHER")),
        None
    );
    assert_eq!(
        runtime_error(policy_text, &runtime("claude", "OTHER")).as_deref(),
        Some("provider workspace credential binding is prohibited by managed policy")
    );
}

#[test]
fn compaction_ceilings_reject_only_values_above_the_ceiling() {
    for key in ["reserve_tokens", "keep_recent_tokens"] {
        let policy_text = format!("[ceilings]\n'agent.compaction.{key}' = 100");
        let runtime = |value: i64| {
            let mut runtime = Runtime::default();
            if key == "reserve_tokens" {
                runtime.compaction.reserve_tokens = value;
            } else {
                runtime.compaction.keep_recent_tokens = value;
            }
            runtime
        };
        assert_eq!(runtime_error(&policy_text, &runtime(99)), None, "{key}");
        assert_eq!(runtime_error(&policy_text, &runtime(100)), None, "{key}");
        assert_eq!(
            runtime_error(&policy_text, &runtime(101)),
            Some(format!(
                "managed policy ceiling exceeded: agent.compaction.{key}"
            ))
        );
    }
}

fn settings() -> SandboxSettings {
    SandboxSettings {
        driver: SandboxDriverMode::Auto,
        network: SandboxNetworkMode::Allow,
        network_policy: Default::default(),
        read_paths: vec!["/a".into()],
        deny_read_paths: vec![],
        allow_env: vec![],
        excluded_commands: vec![],
    }
}

#[test]
fn forced_filtered_policy_cannot_inherit_additional_grants() {
    let forced = "[force.sandbox]\nnetwork='filtered'\n[force.sandbox.network_policy]\nallowed_domains=['a.test']";
    let mut resolved = SandboxSettings {
        network: SandboxNetworkMode::Filtered,
        ..settings()
    };
    resolved
        .network_policy
        .allowed_domains
        .push("a.test".into());
    assert_eq!(sandbox_error(forced, &resolved), None);
    assert!(sandbox_error("[force.sandbox]\nnetwork='filtered'", &resolved).is_some());
    resolved.network_policy.allowed_local_ports.push(1234);
    assert_eq!(
        sandbox_error(forced, &resolved).as_deref(),
        Some("sandbox network policy is forced by managed policy")
    );
}

#[test]
fn managed_filtered_policy_controls_exact_destinations() {
    let filtered = "[force.sandbox]\nnetwork='filtered'";
    let forced = format!(
        "{filtered}\n[force.sandbox.network_policy]\nallowed_destinations=['api.test:443']"
    );
    let mut resolved = SandboxSettings {
        network: SandboxNetworkMode::Filtered,
        ..settings()
    };
    resolved
        .network_policy
        .allowed_destinations
        .push("api.test:443".into());
    assert_eq!(sandbox_error(&forced, &resolved), None);
    assert_eq!(
        sandbox_error(filtered, &resolved).as_deref(),
        Some("sandbox network policy is forced by managed policy")
    );
    resolved.network_policy.allowed_destinations[0] = "api.test:80".into();
    assert!(sandbox_error(&forced, &resolved).is_some());
    assert_eq!(
        apply_error(&forced.replace("api.test:443", "API.test:443"), "").as_deref(),
        Some("invalid sandbox.network_policy.allowed_destinations")
    );
}

#[test]
fn require_sandbox_applies_only_when_true() {
    let off = SandboxSettings {
        driver: SandboxDriverMode::Off,
        ..settings()
    };
    let excluded = SandboxSettings {
        excluded_commands: vec!["git".into()],
        ..settings()
    };
    for policy_text in ["", "require_sandbox = false"] {
        assert_eq!(sandbox_error(policy_text, &off), None, "{policy_text}");
        assert_eq!(sandbox_error(policy_text, &excluded), None, "{policy_text}");
    }
    let required = "require_sandbox = true";
    assert_eq!(sandbox_error(required, &settings()), None);
    assert_eq!(
        sandbox_error(required, &off).as_deref(),
        Some("managed policy prohibits disabling the sandbox")
    );
    assert_eq!(
        sandbox_error(required, &excluded).as_deref(),
        Some("managed sandbox policy prohibits excluded commands")
    );
}

#[test]
fn forced_sandbox_fields_accept_equal_values_and_reject_others() {
    let forced = "[force.sandbox]\ndriver = 'auto'\nnetwork = 'allow'\nread_paths = ['/a']";
    assert_eq!(sandbox_error(forced, &settings()), None);
    let cases = [
        (
            SandboxSettings {
                driver: SandboxDriverMode::Seatbelt,
                ..settings()
            },
            "sandbox driver is forced by managed policy",
        ),
        (
            SandboxSettings {
                network: SandboxNetworkMode::Deny,
                ..settings()
            },
            "sandbox network is forced by managed policy",
        ),
        (
            SandboxSettings {
                read_paths: vec!["/a".into(), "/b".into()],
                ..settings()
            },
            "sandbox field is constrained by managed policy: read_paths",
        ),
    ];
    for (settings, expected) in cases {
        assert_eq!(sandbox_error(forced, &settings).as_deref(), Some(expected));
    }
}

#[test]
fn allowed_mcp_commands_constrain_only_stdio_servers() {
    let policy_text = "allowed_mcp_commands = ['/usr/bin/tool']";
    assert_eq!(
        mcp_error(
            policy_text,
            "[mcp.servers.a]\ntransport = 'stdio'\ncommand = '/usr/bin/tool'\n\
             [mcp.servers.b]\ntransport = 'http'\nurl = 'https://b.test'"
        ),
        None
    );
    assert_eq!(
        mcp_error(
            policy_text,
            "[mcp.servers.a]\ntransport = 'stdio'\ncommand = '/usr/bin/other'"
        )
        .as_deref(),
        Some("MCP command is prohibited by managed policy")
    );
}

#[test]
fn credential_policy_allows_listed_bindings_and_rejects_others_and_oauth() {
    let policy_text = "allowed_credential_variables = ['SAFE']";
    let stdio = |env: &str| {
        format!("[mcp.servers.a]\ntransport = 'stdio'\ncommand = '/bin/a'\nenv = {{ T = '{env}' }}")
    };
    assert_eq!(mcp_error(policy_text, &stdio("${SAFE}")), None);
    assert_eq!(
        mcp_error(policy_text, &stdio("${OTHER}")).as_deref(),
        Some("MCP credential binding is prohibited by managed policy")
    );
    let http = "[mcp.servers.a]\ntransport = 'http'\nurl = 'https://a.test'\n";
    assert_eq!(mcp_error(policy_text, http), None);
    assert_eq!(
        mcp_error(policy_text, &format!("{http}auth = 'none'")),
        None
    );
    assert_eq!(
        mcp_error(policy_text, &format!("{http}auth = 'oauth'")).as_deref(),
        Some("MCP OAuth is prohibited by credential-binding policy")
    );
}
