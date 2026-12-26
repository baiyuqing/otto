//! The read denylist mirror, the usability check on both sides of a reload,
//! and the reloader inputs that are recomputed on every reload: the provider
//! key names and the managed worktrees.

use super::*;
use otto_sandbox::{DriverMode, NetworkMode, Settings};
use tempfile::TempDir;

fn options(home: &TempDir) -> OpenOptions {
    let path = home.path().to_string_lossy().into_owned();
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
            b"ACME_ACCOUNT=acme-account-value".to_vec(),
        ],
        provider_names: vec!["OTTO_API_KEY".to_string()],
        managed_worktrees: vec![path],
    }
}

async fn usable(options: &OpenOptions) -> SandboxRuntime {
    let runtime =
        normalize_sandbox_runtime(open_sandbox_runtime(options, &CancellationToken::new()).await);
    assert!(runtime.info.bash_available, "{:?}", runtime.info);
    runtime
}

fn reloader(home: &TempDir, control: Arc<SandboxSwitch>, api_key_env: &str) -> SandboxReloader {
    let path = home.path().join("config.toml");
    std::fs::write(&path, "[sandbox]\nnetwork = 'allow'\n").expect("write config");
    SandboxReloader {
        control,
        config_path: path,
        explicit_config: true,
        driver_override: Some("off".to_string()),
        api_key_env: api_key_env.to_string(),
        reopen: options(home),
        cancel: CancellationToken::new(),
        excluded: None,
    }
}

#[tokio::test]
async fn entering_filtered_mode_requires_rebuilding_the_runner() {
    let home = TempDir::new().expect("home");
    let mut requested = options(&home);
    let control = SandboxSwitch::new(usable(&requested).await);
    let original = control.info();
    requested.settings.driver = DriverMode::Seatbelt;
    requested.settings.network = Some(NetworkMode::Filtered);
    let result = control
        .reconfigure(&requested, &CancellationToken::new())
        .await;
    assert_eq!(result, Some(Err(super::RELOAD_FILTERED_NETWORK.into())));
    assert_eq!(control.info(), original);
    control.close().await.unwrap();
}

#[tokio::test]
async fn the_switch_and_the_reloader_report_the_current_read_denylist() {
    let home = TempDir::new().expect("home");
    let mut runtime = usable(&options(&home)).await;
    let denylist = ReadDenylist::new(home.path(), vec!["~/private-notes".to_string()]);
    runtime.read_denylist = Some(denylist.clone());
    let control = SandboxSwitch::new(runtime);
    assert_eq!(control.read_denylist(), Some(denylist.clone()));
    let reloader = reloader(&home, Arc::clone(&control), "OTTO_API_KEY");
    assert_eq!(SandboxControl::read_denylist(&reloader), Some(denylist));

    let mut next = usable(&options(&home)).await;
    let replaced = ReadDenylist::new(home.path(), vec!["~/other-notes".to_string()]);
    next.read_denylist = Some(replaced.clone());
    control.reload(next).await.expect("reload");
    assert_eq!(control.read_denylist(), Some(replaced.clone()));
    assert_eq!(SandboxControl::read_denylist(&reloader), Some(replaced));
    control.close().await.expect("close");
}

/// Every one of the four conditions is required of the current runtime.
#[tokio::test]
async fn a_current_runtime_missing_any_usability_condition_refuses_a_reload() {
    let home = TempDir::new().expect("home");
    let options = options(&home);
    let breakers: [fn(&mut SandboxRuntime); 4] = [
        |runtime| runtime.info.bash_available = false,
        |runtime| runtime.executor = None,
        |runtime| runtime.environment = None,
        |runtime| runtime.redactions_complete = false,
    ];
    for (index, breaker) in breakers.into_iter().enumerate() {
        let mut current = usable(&options).await;
        breaker(&mut current);
        let control = SandboxSwitch::new(current);
        let error = control
            .reload(usable(&options).await)
            .await
            .expect_err("a refused reload");
        assert_eq!(error, RELOAD_UNAVAILABLE, "condition {index}");
        control.close().await.expect("close");
    }
}

/// Every one of the four conditions is required of the replacement too; an
/// otherwise-available replacement reports a runtime failure.
#[tokio::test]
async fn a_replacement_missing_any_usability_condition_is_refused() {
    let home = TempDir::new().expect("home");
    let options = options(&home);
    let breakers: [fn(&mut SandboxRuntime); 4] = [
        |runtime| runtime.info.bash_available = false,
        |runtime| runtime.executor = None,
        |runtime| runtime.environment = None,
        |runtime| runtime.redactions_complete = false,
    ];
    let control = SandboxSwitch::new(usable(&options).await);
    let before = control.info();
    for (index, breaker) in breakers.into_iter().enumerate() {
        let mut next = usable(&options).await;
        breaker(&mut next);
        let error = control.reload(next).await.expect_err("a refused reload");
        assert_eq!(
            error,
            format!("{RELOAD_FAILED}: runtime-failure"),
            "condition {index}"
        );
        assert_eq!(control.info(), before, "condition {index}");
    }
    control.close().await.expect("close");
}

/// The reload recomputes the provider key names from the configuration and
/// the selected key variable. Naming `ACME_ACCOUNT` withholds that variable
/// from the child and adds its value to the redactions, which a reload may
/// not change.
#[tokio::test]
async fn the_reload_recomputes_the_provider_key_names() {
    let home = TempDir::new().expect("home");
    let control = SandboxSwitch::new(usable(&options(&home)).await);
    let unchanged = reloader(&home, Arc::clone(&control), "OTTO_API_KEY");
    SandboxControl::reload(&unchanged)
        .await
        .expect("the same key names reload");

    let renamed = reloader(&home, Arc::clone(&control), "ACME_ACCOUNT");
    let error = SandboxControl::reload(&renamed)
        .await
        .expect_err("a new provider key name changes the child environment");
    assert_eq!(error, RELOAD_ENVIRONMENT);
    control.close().await.expect("close");
}

/// The reload rediscovers the managed worktrees of the workspace instead of
/// reusing the list it was given at startup. A directory that is listed only
/// in the stale list stays unwritable after the reload.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_seatbelt_reload_rediscovers_the_managed_worktrees() {
    use std::os::unix::fs::PermissionsExt as _;

    if let Some(reason) = otto_sandbox::seatbelt::driver::unavailable_reason() {
        otto_sandbox::seatbelt::driver::skip_seatbelt_test(
            "a_seatbelt_reload_rediscovers_the_managed_worktrees",
            &reason,
        );
        return;
    }
    let workspace = TempDir::new().expect("workspace");
    let home = TempDir::new().expect("home");
    let stale = TempDir::new().expect("stale worktree");
    let canonical = |dir: &TempDir| {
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
    let initial = OpenOptions {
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
    let runtime = usable(&initial).await;
    let environment = runtime.environment.clone().expect("environment");
    let control = SandboxSwitch::new(runtime);
    let config = home.path().join("config.toml");
    std::fs::write(&config, "[sandbox]\nnetwork = 'deny'\n").expect("write config");
    let mut reopen = initial.clone();
    reopen.managed_worktrees = vec![canonical(&workspace), canonical(&stale)];
    let reloader = SandboxReloader {
        control: Arc::clone(&control),
        config_path: config,
        explicit_config: true,
        driver_override: Some("seatbelt".to_string()),
        api_key_env: "OTTO_API_KEY".to_string(),
        reopen,
        cancel: CancellationToken::new(),
        excluded: None,
    };
    SandboxControl::reload(&reloader).await.expect("reload");

    let write = |target: String| {
        let control = Arc::clone(&control);
        let environment = environment.clone();
        let dir = std::path::PathBuf::from(canonical(&workspace));
        async move {
            let (status, result) = control
                .execute(
                    Request {
                        argv: vec![
                            "/bin/sh".to_string(),
                            "-c".to_string(),
                            format!("printf probe > '{target}'"),
                        ],
                        dir,
                        env: environment,
                        ..Default::default()
                    },
                    Streams {
                        stdout: &mut Vec::new(),
                        stderr: &mut Vec::new(),
                    },
                    &CancellationToken::new(),
                )
                .await;
            assert!(result.is_ok(), "{result:?}");
            status.code
        }
    };
    let inside = Path::new(&canonical(&workspace)).join("probe");
    assert_eq!(write(inside.to_string_lossy().into_owned()).await, 0);
    assert!(inside.exists());
    let outside = Path::new(&canonical(&stale)).join("probe");
    assert_ne!(write(outside.to_string_lossy().into_owned()).await, 0);
    assert!(!outside.exists(), "the stale worktree is not writable");
    control.close().await.expect("close");
}
