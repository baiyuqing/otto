//! `sandbox_provider_environment_names` and `compose_workspace_sandbox`.
//!
//! The `off` driver runs on every host. The Seatbelt cases run only where
//! `sandbox-exec` works; with `OTTO_REQUIRE_SEATBELT=1` a host that cannot run
//! them fails instead of skipping.

use super::*;
use otto_config::ProviderEntry;
use otto_sandbox::info::SandboxMode;

#[test]
fn provider_environment_names_are_the_fixed_selected_and_configured_names_sorted() {
    let mut file = File::default();
    file.providers.insert(
        "keyed".into(),
        ProviderEntry {
            api_key_env: "FIXTURE_KEYED_KEY".into(),
            ..ProviderEntry::default()
        },
    );
    file.providers.insert(
        "workspace".into(),
        ProviderEntry {
            workspace_id_env: "FIXTURE_WORKSPACE_ID".into(),
            ..ProviderEntry::default()
        },
    );
    file.providers.insert(
        "duplicate".into(),
        ProviderEntry {
            api_key_env: "OTTO_API_KEY".into(),
            ..ProviderEntry::default()
        },
    );
    file.plugins.bindings.insert(
        "fixture-plugin".into(),
        otto_config::PluginBindings {
            env: Some([("TOKEN".to_string(), "${FIXTURE_PLUGIN_VAR}".to_string())].into()),
            ..Default::default()
        },
    );
    assert_eq!(
        sandbox_provider_environment_names(&file, "FIXTURE_SELECTED_KEY"),
        [
            "ANTHROPIC_API_KEY",
            "FIXTURE_KEYED_KEY",
            "FIXTURE_PLUGIN_VAR",
            "FIXTURE_SELECTED_KEY",
            "FIXTURE_WORKSPACE_ID",
            "OTTO_API_KEY",
        ]
    );
    assert_eq!(
        sandbox_provider_environment_names(&file, ""),
        [
            "ANTHROPIC_API_KEY",
            "FIXTURE_KEYED_KEY",
            "FIXTURE_PLUGIN_VAR",
            "FIXTURE_WORKSPACE_ID",
            "OTTO_API_KEY",
        ]
    );
    assert_eq!(
        sandbox_provider_environment_names(&File::default(), ""),
        ["ANTHROPIC_API_KEY", "OTTO_API_KEY"]
    );
}

struct Fixture {
    _workspace: tempfile::TempDir,
    _sessions: tempfile::TempDir,
    builder: Builder,
}

/// A fixture builder over a canonical temporary workspace.
fn fixture() -> Fixture {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let canonical = canonical_directory(workspace.path()).expect("canonical workspace");
    let builder = crate::fixtures::builder(&canonical, sessions.path());
    Fixture {
        _workspace: workspace,
        _sessions: sessions,
        builder,
    }
}

fn settings(driver: &str) -> SandboxSettings {
    resolve_sandbox_settings(&File::default(), Some(driver)).expect("sandbox settings")
}

async fn compose(builder: &mut Builder, driver: &str, elevate: bool) -> (WorkspaceSandbox, String) {
    let mut stderr = Vec::new();
    let sandbox = compose_workspace_sandbox(
        builder,
        &settings(driver),
        "ALPHA_KEY",
        elevate,
        &CancellationToken::new(),
        &mut stderr,
    )
    .await;
    (sandbox, String::from_utf8(stderr).expect("UTF-8 warning"))
}

/// `off` has an executor, so bash is available and a reloader exists. The
/// elevated approval executor exists only under Seatbelt.
#[tokio::test]
async fn an_off_sandbox_with_a_complete_boundary_gets_bash_and_a_reloader() {
    let mut fixture = fixture();
    let builder = &mut fixture.builder;
    let (sandbox, stderr) = compose(builder, "off", true).await;

    assert_eq!(builder.sandbox_info.mode, SandboxMode::Off);
    assert!(builder.sandbox_info.bash_available);
    assert!(builder.command_executor.is_some());
    assert!(builder.sandbox_environment.is_some());
    assert!(builder.sandbox_secrets_complete);
    assert!(builder.effective_sandbox_info().bash_available);

    assert!(sandbox.approval_executor.is_none());
    assert!(sandbox.approval_environment.is_none());
    assert!(builder.excluded_commands.is_none());
    assert!(builder.bash_approvals.is_none());

    let reloader = sandbox.reloader.as_ref().expect("reloader");
    assert_eq!(reloader.api_key_env, "ALPHA_KEY");
    assert_eq!(
        reloader.reopen.provider_names,
        sandbox_provider_environment_names(&builder.config, "ALPHA_KEY")
    );
    assert!(builder.grant_control.is_some());
    assert_eq!(
        stderr,
        "warning: sandbox is off; bash runs unsandboxed as your user\n"
    );
}

/// An incomplete redaction set before composition stays incomplete after it,
/// whatever the sandbox found. The closed boundary then disables bash, so no
/// reloader is built.
#[tokio::test]
async fn an_off_sandbox_keeps_an_incomplete_boundary_closed() {
    let mut fixture = fixture();
    let builder = &mut fixture.builder;
    builder.sandbox_secrets_complete = false;
    let (sandbox, stderr) = compose(builder, "off", true).await;

    assert!(!builder.sandbox_secrets_complete);
    assert_eq!(builder.sandbox_info.mode, SandboxMode::Off);
    assert!(builder.command_executor.is_some());
    assert!(!builder.effective_sandbox_info().bash_available);
    assert!(sandbox.reloader.is_none());
    assert!(builder.grant_control.is_none());
    assert!(sandbox.approval_executor.is_none());
    assert!(builder.excluded_commands.is_none());
    assert_eq!(
        stderr,
        "warning: bash is unavailable because the configured sandbox could not be established \
         (reason: environment-rejected); file tools remain available\n"
    );
}

/// A host whose `sandbox-exec` works, with the private cache base Seatbelt
/// needs under the builder home.
#[cfg(target_os = "macos")]
fn seatbelt_fixture(test: &str) -> Option<(Fixture, tempfile::TempDir)> {
    use std::os::unix::fs::PermissionsExt as _;

    if let Some(reason) = otto_sandbox::seatbelt::driver::unavailable_reason() {
        otto_sandbox::seatbelt::driver::skip_seatbelt_test(test, &reason);
        return None;
    }
    let mut fixture = fixture();
    let home = tempfile::tempdir().expect("home");
    let home_path = canonical_directory(home.path()).expect("canonical home");
    let caches = home_path.join("Library/Caches");
    std::fs::create_dir_all(&caches).expect("cache base");
    for directory in [caches.parent().expect("library"), caches.as_path()] {
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .expect("cache mode");
    }
    let shared = fixture.builder.shared_mut();
    shared.home = home_path.to_string_lossy().into_owned();
    shared.host_entries = vec![
        b"PATH=/usr/bin:/bin".to_vec(),
        format!("HOME={}", home_path.display()).into_bytes(),
    ];
    Some((fixture, home))
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_seatbelt_sandbox_gets_the_elevated_executor_and_excluded_commands() {
    let Some((mut fixture, _home)) = seatbelt_fixture("startup_seatbelt_elevated_executor") else {
        return;
    };
    let builder = &mut fixture.builder;
    let (sandbox, stderr) = compose(builder, "seatbelt", false).await;

    assert_eq!(builder.sandbox_info.mode, SandboxMode::Seatbelt, "{stderr}");
    assert!(builder.sandbox_secrets_complete);
    assert!(sandbox.approval_executor.is_some());
    assert!(sandbox.approval_environment.is_some());
    assert!(builder.excluded_commands.is_some());
    // `elevate` is false: no bash approvals.
    assert!(builder.bash_approvals.is_none());
    assert!(sandbox.reloader.is_some());
    assert!(builder.grant_control.is_some());
    assert_eq!(stderr, "");
}

/// The redactions of the elevated environment cannot complete a set that was
/// incomplete before composition.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_seatbelt_sandbox_keeps_an_incomplete_boundary_closed() {
    let Some((mut fixture, _home)) = seatbelt_fixture("startup_seatbelt_incomplete_boundary")
    else {
        return;
    };
    let builder = &mut fixture.builder;
    builder.sandbox_secrets_complete = false;
    let (sandbox, stderr) = compose(builder, "seatbelt", true).await;

    assert_eq!(builder.sandbox_info.mode, SandboxMode::Seatbelt, "{stderr}");
    assert!(sandbox.approval_executor.is_some());
    assert!(builder.bash_approvals.is_some());
    assert!(!builder.sandbox_secrets_complete);
    assert!(!builder.effective_sandbox_info().bash_available);
    assert!(sandbox.reloader.is_none());
    assert!(builder.grant_control.is_none());
}
