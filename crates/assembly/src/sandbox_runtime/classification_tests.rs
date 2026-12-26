//! Reason mapping, the Seatbelt status value, the merged redaction set of the
//! child environment, and the Seatbelt open and reconfigure paths that must
//! fail closed when the child environment is rejected.

use super::child_environment::resolve_child;
use super::*;
use otto_sandbox::UnavailableReason;

fn direct_options(workspace: &Path) -> OpenOptions {
    let path = workspace.to_string_lossy().into_owned();
    OpenOptions {
        settings: Settings {
            driver: DriverMode::Off,
            network: Some(NetworkMode::Allow),
            network_policy: Default::default(),
            read_paths: Vec::new(),
            deny_read_paths: Vec::new(),
            allow_env: Vec::new(),
        },
        workspace: path.clone(),
        shell: "/bin/sh".to_string(),
        home: path.clone(),
        host_entries: vec![
            b"PATH=/usr/bin:/bin".to_vec(),
            b"OTTO_API_KEY=sk-child-value".to_vec(),
        ],
        provider_names: vec!["OTTO_API_KEY".to_string()],
        managed_worktrees: vec![path],
    }
}

#[test]
fn driver_errors_map_to_their_sandbox_reasons() {
    for (native, expected) in [
        (
            UnavailableReason::SeatbeltMissing,
            SandboxReason::SeatbeltMissing,
        ),
        (
            UnavailableReason::SelfTestFailed,
            SandboxReason::SelfTestFailed,
        ),
        (UnavailableReason::InvalidShell, SandboxReason::InvalidShell),
    ] {
        assert_eq!(open_reason(&Error::Unavailable(native)), expected);
        assert_eq!(executor_reason(&Error::Unavailable(native)), expected);
    }
    assert_eq!(
        open_reason(&Error::UnsupportedPolicy),
        SandboxReason::PolicyUnsupported
    );
    assert_eq!(
        executor_reason(&Error::UnsupportedPolicy),
        SandboxReason::PolicyUnsupported
    );
    assert_eq!(open_reason(&Error::Closed), SandboxReason::RuntimeFailure);
    assert_eq!(
        executor_reason(&Error::ChildLaunch),
        SandboxReason::RuntimeFailure
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_reconfigure_error_keeps_its_reason_unless_the_reload_was_cancelled() {
    let cancel = CancellationToken::new();
    assert_eq!(
        reconfigure_reason(&Error::UnsupportedPolicy, &cancel),
        SandboxReason::PolicyUnsupported
    );
    assert_eq!(
        reconfigure_reason(
            &Error::Unavailable(UnavailableReason::SeatbeltMissing),
            &cancel
        ),
        SandboxReason::SeatbeltMissing
    );
    cancel.cancel();
    assert_eq!(
        reconfigure_reason(&Error::UnsupportedPolicy, &cancel),
        SandboxReason::RuntimeFailure
    );
}

#[cfg(target_os = "macos")]
#[test]
fn the_seatbelt_status_carries_the_network_and_both_omitted_path_lists() {
    assert_eq!(
        seatbelt_sandbox_info(
            NetworkMode::Deny,
            vec!["/opt/inert".to_string()],
            vec!["~/.ssh".to_string()],
        ),
        SandboxInfo {
            mode: SandboxMode::Seatbelt,
            network: SandboxNetwork::Denied,
            bash_available: true,
            reason: SandboxReason::None,
            inert_read_paths: vec!["/opt/inert".to_string()],
            skipped_deny_paths: vec!["~/.ssh".to_string()],
            ..Default::default()
        }
    );
    assert_eq!(
        seatbelt_sandbox_info(NetworkMode::Allow, Vec::new(), Vec::new()).network,
        SandboxNetwork::Allowed
    );
}

/// Only a Seatbelt runtime is reconfigured in place; for every other runtime
/// the caller opens a replacement.
#[tokio::test]
async fn a_direct_runtime_is_never_reconfigured_in_place() {
    let dir = tempfile::tempdir().expect("temp dir");
    let options = direct_options(dir.path());
    let cancel = CancellationToken::new();
    let mut runtime = open_sandbox_runtime(&options, &cancel).await;
    assert!(runtime.info.bash_available, "{:?}", runtime.info);
    assert_eq!(runtime.reconfigure(&options, &cancel).await, None);
    runtime.close().expect("close");
}

/// Off macOS, `auto` has no confined driver: the runtime fails closed and
/// keeps the host redactions.
#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn auto_without_seatbelt_is_an_unsupported_platform() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut options = direct_options(dir.path());
    options.settings.driver = DriverMode::Auto;
    let runtime = open_sandbox_runtime(&options, &CancellationToken::new()).await;
    assert_eq!(runtime.info.mode, SandboxMode::Unavailable);
    assert_eq!(runtime.info.reason_code(), "unsupported-platform");
    assert!(runtime.executor.is_none());
    assert_eq!(runtime.redaction_values, vec!["sk-child-value".to_string()]);
    assert!(runtime.redactions_complete);
}

#[test]
fn the_child_redactions_are_the_union_with_the_host_values() {
    let dir = tempfile::tempdir().expect("temp dir");
    let options = direct_options(dir.path());
    let host = vec!["host-only-secret-value".to_string()];
    let child = resolve_child(&options, None, &host, true);
    assert!(child.usable);
    assert_eq!(child.entries, Some(vec!["PATH=/usr/bin:/bin".to_string()]));
    assert_eq!(
        child.redactions,
        vec![
            "host-only-secret-value".to_string(),
            "sk-child-value".to_string()
        ]
    );
    assert!(child.complete);
}

#[test]
fn an_incomplete_host_set_makes_the_child_set_incomplete() {
    let dir = tempfile::tempdir().expect("temp dir");
    let options = direct_options(dir.path());
    let host = vec!["host-only-secret-value".to_string()];
    let child = resolve_child(&options, None, &host, false);
    assert!(child.usable, "completeness does not decide usability");
    assert_eq!(
        child.redactions,
        vec![
            "host-only-secret-value".to_string(),
            "sk-child-value".to_string()
        ]
    );
    assert!(!child.complete);
}

/// The merge stops at the collector ceiling of 512 values: the host values
/// fill it, the child value does not fit, and the set is incomplete.
#[test]
fn a_merge_past_the_collector_ceiling_is_incomplete() {
    let dir = tempfile::tempdir().expect("temp dir");
    let options = direct_options(dir.path());
    let host: Vec<String> = (0..otto_redact::safetext::MAX_SECRET_VALUES)
        .map(|index| format!("host-value-{index:04}"))
        .collect();
    let child = resolve_child(&options, None, &host, true);
    assert!(child.usable);
    assert_eq!(
        child.redactions.len(),
        otto_redact::safetext::MAX_SECRET_VALUES
    );
    assert!(!child.redactions.contains(&"sk-child-value".to_string()));
    assert!(!child.complete);
}

/// A real Seatbelt open over `/usr/bin/sandbox-exec`, or `None` with a printed
/// reason when the host cannot run it (`OTTO_REQUIRE_SEATBELT=1` makes that a
/// failure).
#[cfg(target_os = "macos")]
struct SeatbeltHost {
    _workspace: tempfile::TempDir,
    _home: tempfile::TempDir,
    options: OpenOptions,
}

#[cfg(target_os = "macos")]
fn seatbelt_host(test: &str) -> Option<SeatbeltHost> {
    use std::os::unix::fs::PermissionsExt as _;

    if let Some(reason) = otto_sandbox::seatbelt::driver::unavailable_reason() {
        otto_sandbox::seatbelt::driver::skip_seatbelt_test(test, &reason);
        return None;
    }
    let workspace = tempfile::TempDir::new().expect("workspace");
    let home = tempfile::TempDir::new().expect("home");
    let canonical = |dir: &tempfile::TempDir| {
        std::fs::canonicalize(dir.path())
            .expect("canonical directory")
            .to_string_lossy()
            .into_owned()
    };
    let caches = Path::new(&canonical(&home)).join("Library/Caches");
    std::fs::create_dir_all(&caches).expect("cache base");
    for directory in [caches.parent().expect("library"), caches.as_path()] {
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .expect("cache mode");
    }
    let options = OpenOptions {
        settings: Settings {
            driver: DriverMode::Seatbelt,
            network: Some(NetworkMode::Deny),
            network_policy: Default::default(),
            read_paths: Vec::new(),
            deny_read_paths: Vec::new(),
            allow_env: Vec::new(),
        },
        workspace: canonical(&workspace),
        shell: "/bin/sh".to_string(),
        home: canonical(&home),
        host_entries: vec![
            b"PATH=/usr/bin:/bin".to_vec(),
            format!("HOME={}", canonical(&home)).into_bytes(),
        ],
        provider_names: vec!["OTTO_API_KEY".to_string()],
        managed_worktrees: vec![canonical(&workspace)],
    };
    Some(SeatbeltHost {
        _workspace: workspace,
        _home: home,
        options,
    })
}

/// The host values fill the collector exactly, so the host resolves but the
/// child, which must also redact the driver's private paths, is rejected. The
/// open then fails closed instead of binding an executor with no environment.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_seatbelt_open_whose_child_environment_is_rejected_fails_closed() {
    let Some(host) =
        seatbelt_host("a_seatbelt_open_whose_child_environment_is_rejected_fails_closed")
    else {
        return;
    };
    let mut options = host.options.clone();
    for index in 0..otto_redact::safetext::MAX_SECRET_VALUES {
        options.provider_names.push(format!("ACME_KEY_{index:04}"));
        options
            .host_entries
            .push(format!("ACME_KEY_{index:04}=acme-value-{index:04}").into_bytes());
    }
    let runtime = open_sandbox_runtime(&options, &CancellationToken::new()).await;
    assert_eq!(
        runtime.info.mode,
        SandboxMode::Unavailable,
        "{:?}",
        runtime.info
    );
    assert_eq!(runtime.info.reason_code(), "environment-rejected");
    assert!(runtime.executor.is_none());
    assert!(runtime.environment.is_none());
    assert!(!runtime.redactions_complete);
    runtime.close().expect("nothing left to close");
}

/// A private directory that is no longer owner-only rejects the child
/// environment on reconfigure. That is a failure of the reload, not a changed
/// environment.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_reconfigure_whose_child_environment_is_rejected_fails_with_that_reason() {
    use std::os::unix::fs::PermissionsExt as _;

    let Some(host) =
        seatbelt_host("a_reconfigure_whose_child_environment_is_rejected_fails_with_that_reason")
    else {
        return;
    };
    let cancel = CancellationToken::new();
    let mut runtime = open_sandbox_runtime(&host.options, &cancel).await;
    assert!(runtime.info.bash_available, "{:?}", runtime.info);
    let temp = runtime
        .environment
        .as_ref()
        .expect("environment")
        .iter()
        .find_map(|entry| entry.strip_prefix("TMPDIR="))
        .map(std::path::PathBuf::from)
        .expect("private temp");
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let result = runtime.reconfigure(&host.options, &cancel).await;
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o700)).expect("chmod back");
    assert_eq!(
        result,
        Some(Err(ReconfigureError::Failed(
            SandboxReason::EnvironmentRejected
        )))
    );
    assert_eq!(
        runtime.info.mode,
        SandboxMode::Seatbelt,
        "the runtime is unchanged"
    );
    runtime.close().expect("close");
}

/// With the sandbox off, the unsandboxed-bash warning needs all three of an
/// unconfined network, usable bash and no reason; any one missing gives none.
#[test]
fn the_sandbox_off_warning_needs_unconfined_network_usable_bash_and_no_reason() {
    let off = |network, bash_available, reason| SandboxInfo {
        mode: SandboxMode::Off,
        network,
        bash_available,
        reason,
        ..Default::default()
    };
    assert_eq!(
        sandbox_runtime_warning(&off(SandboxNetwork::Unconfined, true, SandboxReason::None))
            .as_deref(),
        Some("warning: sandbox is off; bash runs unsandboxed as your user\n")
    );
    for (network, bash_available, reason) in [
        (SandboxNetwork::Denied, true, SandboxReason::None),
        (SandboxNetwork::Unconfined, false, SandboxReason::None),
        (
            SandboxNetwork::Unconfined,
            true,
            SandboxReason::SeatbeltMissing,
        ),
        (SandboxNetwork::Denied, false, SandboxReason::None),
    ] {
        assert_eq!(
            sandbox_runtime_warning(&off(network, bash_available, reason)),
            None,
            "{network:?} {bash_available} {reason:?}"
        );
    }
}
