//! The process sandbox switch and the `[sandbox]` reloader.
//!
//! The composition root (`otto_cli::run`) opens one sandbox and hands it to a
//! [`SandboxSwitch`]; the bash tool captures the switch as its executor, so
//! `/sandbox reload`, `POST /v1/sandbox/reload` and the TUI all replace the
//! runtime underneath a live session instead of restarting the process. A
//! Seatbelt runtime that stays Seatbelt is reconfigured in place; any other
//! reload opens a replacement runtime.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use otto_config::File;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use otto_sandbox::control::SandboxControl;
use otto_sandbox::{CommandExecutor, Error as SandboxError, ExitStatus, Request, Streams};

use crate::sandbox_runtime::{
    CloseError, OpenOptions, ReconfigureError, SandboxRuntime, normalize_sandbox_runtime,
    open_sandbox_runtime, settings_from_config,
};
use otto_sandbox::info::{SandboxInfo, SandboxNetwork};
use otto_sandbox::read_denylist::ReadDenylist;

const RELOAD_UNAVAILABLE: &str = "sandbox reload requires a usable sandbox; restart otto";
const RELOAD_ENVIRONMENT: &str =
    "sandbox reload cannot apply allow_env or driver changes; restart otto";
const RELOAD_FILTERED_NETWORK: &str =
    "sandbox reload cannot switch into or out of filtered networking; restart otto";
const RELOAD_FAILED: &str = "sandbox reload failed";

/// Owns the process sandbox runtime behind a stable [`CommandExecutor`].
///
/// The bash tool captures its executor when a runner is built, so replacing
/// the runtime here applies new sandbox configuration without rebuilding the
/// session, the runner, or the tool set.
///
/// Concurrency: [`SandboxSwitch::execute`] holds the read half for the whole
/// command, so a reload that arrives mid-command waits for it rather than
/// closing the executor underneath it. [`SandboxSwitch::info`] reads a
/// separate mirror instead, because a controller calls it while holding its
/// own lock and must never wait on a reload.
pub struct SandboxSwitch {
    /// `None` once closed.
    current: RwLock<Option<SandboxRuntime>>,
    info: Mutex<SandboxInfo>,
    /// Mirror of the current runtime's read denylist, read like `info`.
    read_denylist: Mutex<Option<ReadDenylist>>,
}

impl SandboxSwitch {
    pub fn new(runtime: SandboxRuntime) -> Arc<Self> {
        let info = runtime.info.clone();
        let read_denylist = runtime.read_denylist.clone();
        Arc::new(Self {
            current: RwLock::new(Some(runtime)),
            info: Mutex::new(info),
            read_denylist: Mutex::new(read_denylist),
        })
    }

    /// The sandbox state now in effect.
    pub fn info(&self) -> SandboxInfo {
        self.info
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    /// The read denylist the current Seatbelt runtime enforces; `None` for
    /// every other runtime.
    pub fn read_denylist(&self) -> Option<ReadDenylist> {
        self.read_denylist
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    /// Applies `options` to the current Seatbelt runtime in place, holding the
    /// write lock for the whole call so no command runs while the profile is
    /// rewritten.
    ///
    /// `None` when there is nothing to reconfigure: the switch is closed, the
    /// current runtime is not usable, or [`SandboxRuntime::reconfigure`] does
    /// not apply. The caller then opens a replacement runtime and calls
    /// [`SandboxSwitch::reload`].
    pub(crate) async fn reconfigure(
        &self,
        options: &OpenOptions,
        cancel: &CancellationToken,
    ) -> Option<Result<SandboxInfo, String>> {
        let mut guard = self.current.write().await;
        let runtime = guard.as_mut().filter(|runtime| usable(runtime))?;
        // Web tools capture network availability when the runner is built.
        // Rule changes remain reloadable as long as filtered mode stays active.
        if (runtime.info.network == SandboxNetwork::Filtered)
            != (options.settings.network == Some(otto_sandbox::NetworkMode::Filtered))
        {
            return Some(Err(RELOAD_FILTERED_NETWORK.to_string()));
        }
        let result = runtime.reconfigure(options, cancel).await?;
        Some(match result {
            Ok(()) => {
                let info = runtime.info.clone();
                *self
                    .info
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = info.clone();
                *self
                    .read_denylist
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = runtime.read_denylist.clone();
                Ok(info)
            }
            Err(ReconfigureError::EnvironmentChanged) => Err(RELOAD_ENVIRONMENT.to_string()),
            Err(ReconfigureError::Failed(reason)) => {
                Err(format!("{RELOAD_FAILED}: {}", reason.as_str()))
            }
        })
    }

    /// Installs `next` when it can replace the current runtime in place. The
    /// rejected runtime is always closed and the current one left untouched, so
    /// a failed reload leaves bash working exactly as it did before.
    pub async fn reload(&self, next: SandboxRuntime) -> Result<SandboxInfo, String> {
        let mut guard = self.current.write().await;
        let rejected = match guard.as_ref() {
            None => Some(RELOAD_UNAVAILABLE.to_string()),
            Some(current) if !usable(current) => Some(RELOAD_UNAVAILABLE.to_string()),
            Some(_) if !usable(&next) => {
                Some(format!("{RELOAD_FAILED}: {}", reload_reason(&next.info)))
            }
            Some(current)
                if (current.info.network == SandboxNetwork::Filtered)
                    != (next.info.network == SandboxNetwork::Filtered) =>
            {
                Some(RELOAD_FILTERED_NETWORK.to_string())
            }
            Some(current)
                if next.environment != current.environment
                    || next.redaction_values != current.redaction_values =>
            {
                Some(RELOAD_ENVIRONMENT.to_string())
            }
            Some(_) => None,
        };
        if let Some(message) = rejected {
            drop(guard);
            let _ = next.close();
            return Err(message);
        }
        let info = next.info.clone();
        let read_denylist = next.read_denylist.clone();
        let previous = guard.replace(next).expect("a usable current runtime");
        *self
            .info
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = info.clone();
        *self
            .read_denylist
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = read_denylist;
        drop(guard);
        // Publication is the commit point. An Err here would roll back the
        // config file and skip updating command exclusions despite the swap.
        Ok(SandboxInfo {
            retired_cleanup_failed: previous.close().is_err(),
            ..info
        })
    }

    /// Shuts the current runtime down. Idempotent.
    pub async fn close(&self) -> Result<(), CloseError> {
        match self.current.write().await.take() {
            Some(runtime) => runtime.close(),
            None => Ok(()),
        }
    }
}

// A workspace can disappear without an explicit process shutdown (unload,
// failed composition, or cancellation). Retire its private tree when the
// last executor/reloader reference goes away, never underneath a live user.
impl Drop for SandboxSwitch {
    fn drop(&mut self) {
        if let Some(runtime) = self.current.get_mut().take() {
            let _ = runtime.close();
        }
    }
}

#[async_trait::async_trait]
impl CommandExecutor for SandboxSwitch {
    async fn execute(
        &self,
        request: Request,
        streams: Streams<'_>,
        cancel: &CancellationToken,
    ) -> (ExitStatus, Result<(), SandboxError>) {
        let guard = self.current.read().await;
        let Some(executor) = guard.as_ref().and_then(|runtime| runtime.executor.as_ref()) else {
            // ponytail: reusing `Error::Closed` keeps the shared sandbox error
            // set untouched for one unreachable-in-practice branch.
            return (ExitStatus::default(), Err(SandboxError::Closed));
        };
        executor.execute(request, streams, cancel).await
    }
}

fn usable(runtime: &SandboxRuntime) -> bool {
    runtime.info.bash_available
        && runtime.executor.is_some()
        && runtime.environment.is_some()
        && runtime.redactions_complete
}

/// Names why a replacement runtime is unusable. An otherwise-available runtime
/// only reaches here with incomplete redactions, which the reason codes report
/// as a runtime failure.
fn reload_reason(info: &SandboxInfo) -> &'static str {
    match info.reason_code() {
        "" => otto_sandbox::info::SandboxReason::RuntimeFailure.as_str(),
        code => code,
    }
}

/// Re-reads the configuration file and applies the result to the process
/// sandbox: in place for a Seatbelt runtime that stays Seatbelt, by replacing
/// the runtime otherwise. Everything except the `[sandbox]` table is fixed at startup: the
/// workspace, shell, home, host environment, and the provider key name the
/// sandbox environment was resolved from.
pub struct SandboxReloader {
    pub control: Arc<SandboxSwitch>,
    pub(crate) config_path: PathBuf,
    pub(crate) explicit_config: bool,
    pub(crate) driver_override: Option<String>,
    pub(crate) api_key_env: String,
    pub(crate) reopen: OpenOptions,
    pub(crate) cancel: CancellationToken,
    pub(crate) excluded: Option<Arc<otto_shell_tool::bash::ExcludedCommands>>,
}

#[async_trait::async_trait]
impl SandboxControl for SandboxReloader {
    fn info(&self) -> SandboxInfo {
        self.with_exclusions(self.control.info())
    }

    fn network_policy(&self) -> Option<otto_sandbox::network::NetworkPolicy> {
        let current = self.control.current.try_read().ok()?;
        current.as_ref()?.network_policy()
    }

    fn read_denylist(&self) -> Option<ReadDenylist> {
        self.control.read_denylist()
    }

    async fn reload(&self) -> Result<SandboxInfo, String> {
        let file = self.load_config()?;
        let settings =
            crate::startup::resolve_sandbox_settings(&file, self.driver_override.as_deref())?;
        let options = OpenOptions {
            settings: settings_from_config(&settings),
            provider_names: crate::startup::sandbox_provider_environment_names(
                &file,
                &self.api_key_env,
            ),
            managed_worktrees: otto_sandbox::worktrees::managed(Path::new(&self.reopen.workspace)),
            ..self.reopen.clone()
        };
        let info = match self.control.reconfigure(&options, &self.cancel).await {
            Some(result) => result?,
            None => {
                let next =
                    normalize_sandbox_runtime(open_sandbox_runtime(&options, &self.cancel).await);
                self.control.reload(next).await?
            }
        };
        if let Some(excluded) = &self.excluded {
            excluded.set_entries(settings.excluded_commands.clone());
        }
        Ok(self.with_exclusions(info))
    }
}

impl SandboxReloader {
    fn with_exclusions(&self, mut info: SandboxInfo) -> SandboxInfo {
        if info.mode == otto_sandbox::info::SandboxMode::Seatbelt {
            info.excluded_commands = Some(
                self.excluded
                    .as_ref()
                    .map(|list| list.entries())
                    .unwrap_or_default(),
            );
        }
        info
    }

    fn load_config(&self) -> Result<File, String> {
        otto_config_store::layered::load(
            Path::new(&self.reopen.home),
            &self.config_path,
            self.explicit_config,
            Path::new(&self.reopen.workspace),
        )
        .map(|loaded| loaded.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use otto_sandbox::{DriverMode, NetworkMode, Settings};
    use tempfile::TempDir;

    /// The off driver opens no child. A sensitive name reaches the child
    /// only through `allow_env`, which a reload may not change.
    fn options(home: &TempDir, allow_env: &[&str]) -> OpenOptions {
        let path = home.path().to_string_lossy().into_owned();
        OpenOptions {
            settings: Settings {
                driver: DriverMode::Off,
                network: Some(NetworkMode::Allow),
                allow_env: allow_env.iter().map(|name| name.to_string()).collect(),
                ..Settings::default()
            },
            workspace: path.clone(),
            shell: "/bin/sh".to_string(),
            home: path.clone(),
            host_entries: vec![
                b"PATH=/usr/bin:/bin".to_vec(),
                b"GH_TOKEN=token-value".to_vec(),
            ],
            provider_names: vec!["OTTO_API_KEY".to_string()],
            managed_worktrees: vec![path.clone()],
        }
    }

    async fn open_runtime(options: &OpenOptions) -> SandboxRuntime {
        normalize_sandbox_runtime(open_sandbox_runtime(options, &CancellationToken::new()).await)
    }

    async fn usable_runtime(home: &TempDir, allow_env: &[&str]) -> SandboxRuntime {
        open_runtime(&options(home, allow_env)).await
    }

    /// A runtime that cannot run bash: an absent workspace is a policy the
    /// driver cannot enforce, and the open fails closed with no executor.
    async fn unavailable_runtime(home: &TempDir) -> SandboxRuntime {
        let mut options = options(home, &[]);
        options.workspace = home.path().join("missing").to_string_lossy().into_owned();
        open_runtime(&options).await
    }

    /// Runs `printf ok` through the switch and returns what the child wrote.
    async fn printf_ok(
        control: &SandboxSwitch,
        home: &TempDir,
    ) -> (Result<(), SandboxError>, String) {
        let mut stdout = Vec::new();
        let (_, result) = control
            .execute(
                Request {
                    argv: vec![
                        "/bin/sh".to_string(),
                        "-c".to_string(),
                        "printf ok".to_string(),
                    ],
                    dir: std::fs::canonicalize(home.path()).expect("canonical home"),
                    env: vec!["PATH=/usr/bin:/bin".to_string()],
                    ..Default::default()
                },
                Streams {
                    stdout: &mut stdout,
                    stderr: &mut Vec::new(),
                },
                &CancellationToken::new(),
            )
            .await;
        (result, String::from_utf8_lossy(&stdout).into_owned())
    }

    #[tokio::test]
    async fn commands_run_through_whichever_runtime_is_installed() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
        assert!(control.info().bash_available);
        let (result, output) = printf_ok(&control, &home).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "ok");

        let info = control
            .reload(usable_runtime(&home, &[]).await)
            .await
            .expect("reload");
        assert_eq!(info, control.info());

        // The replacement is the one now serving; the previous one is closed.
        let (result, output) = printf_ok(&control, &home).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "ok");
        control.close().await.expect("close");
    }

    /// The `allow_env` case and the redaction-value case share one rejection,
    /// and through the real open path one input moves both: a name the child
    /// gains is also a value the redactor must learn, so a single test covers
    /// the pair.
    #[tokio::test]
    async fn a_replacement_that_changes_the_child_environment_is_refused() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
        let before = control.info();

        let next = usable_runtime(&home, &["GH_TOKEN"]).await;
        let error = control.reload(next).await.expect_err("a refused reload");
        assert_eq!(error, RELOAD_ENVIRONMENT);
        assert_eq!(control.info(), before, "the current runtime is untouched");

        let (result, output) = printf_ok(&control, &home).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "ok", "the previous runtime still serves");
        control.close().await.expect("close");
    }

    #[tokio::test]
    async fn an_unusable_replacement_is_refused_and_names_its_reason() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
        let before = control.info();

        let error = control
            .reload(unavailable_runtime(&home).await)
            .await
            .expect_err("a refused reload");
        assert_eq!(error, format!("{RELOAD_FAILED}: policy-unsupported"));
        assert_eq!(control.info(), before);
        control.close().await.expect("close");
    }

    #[tokio::test]
    async fn a_reload_needs_a_usable_current_runtime() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(unavailable_runtime(&home).await);

        let error = control
            .reload(usable_runtime(&home, &[]).await)
            .await
            .expect_err("a refused reload");
        assert_eq!(error, RELOAD_UNAVAILABLE);
    }

    #[tokio::test]
    async fn a_closed_switch_runs_nothing_and_reloads_nothing() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
        control.close().await.expect("close");
        control.close().await.expect("close is idempotent");

        let (result, _) = printf_ok(&control, &home).await;
        assert!(result.is_err(), "a closed switch must not run commands");

        let error = control
            .reload(usable_runtime(&home, &[]).await)
            .await
            .expect_err("a refused reload");
        assert_eq!(error, RELOAD_UNAVAILABLE);
    }

    fn reloader(home: &TempDir, config: &str, control: Arc<SandboxSwitch>) -> SandboxReloader {
        let path = home.path().join("config.toml");
        std::fs::write(&path, config).expect("write config");
        SandboxReloader {
            control,
            config_path: path,
            explicit_config: true,
            driver_override: Some("off".to_string()),
            api_key_env: "OTTO_API_KEY".to_string(),
            reopen: options(home, &[]),
            cancel: CancellationToken::new(),
            excluded: None,
        }
    }

    #[tokio::test]
    async fn a_reload_reopens_the_sandbox_from_the_configuration_file() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
        let reloader = reloader(
            &home,
            "[sandbox]\nnetwork = 'allow'\n",
            Arc::clone(&control),
        );

        let info = SandboxControl::reload(&reloader).await.expect("reload");
        assert!(info.bash_available);
        assert_eq!(control.info(), info);

        let (result, output) = printf_ok(&control, &home).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "ok");
        control.close().await.expect("close");
    }

    /// The `[sandbox]` table really reaches the reopened runtime: an
    /// `allow_env` entry that was not there at startup changes the child
    /// environment, which is exactly what a reload may not do.
    #[tokio::test]
    async fn the_sandbox_table_is_re_read_on_every_reload() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
        let reloader = reloader(
            &home,
            "[sandbox]\nnetwork = 'allow'\nallow_env = ['GH_TOKEN']\n",
            Arc::clone(&control),
        );

        let error = SandboxControl::reload(&reloader)
            .await
            .expect_err("a refused reload");
        assert_eq!(error, RELOAD_ENVIRONMENT);
        control.close().await.expect("close");
    }

    #[tokio::test]
    async fn an_invalid_configuration_leaves_the_sandbox_alone() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
        let before = control.info();
        let reloader = reloader(
            &home,
            "[sandbox]\nnetwork = 'sometimes'\n",
            Arc::clone(&control),
        );

        SandboxControl::reload(&reloader)
            .await
            .expect_err("an invalid configuration");
        assert_eq!(control.info(), before);

        let (result, output) = printf_ok(&control, &home).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "ok", "the runtime from before the reload serves");
        control.close().await.expect("close");
    }

    fn excluded(
        executor: Arc<SandboxSwitch>,
        entries: &[&str],
    ) -> Arc<otto_shell_tool::bash::ExcludedCommands> {
        Arc::new(otto_shell_tool::bash::ExcludedCommands::new(
            executor,
            Vec::new(),
            entries.iter().map(|entry| entry.to_string()).collect(),
        ))
    }

    #[tokio::test]
    async fn a_reload_replaces_the_excluded_commands_and_a_failed_one_keeps_them() {
        let home = TempDir::new().expect("home");
        let control = SandboxSwitch::new(usable_runtime(&home, &[]).await);
        let list = excluded(Arc::clone(&control), &["old *"]);

        let mut ok = reloader(
            &home,
            "[sandbox]\nnetwork = 'allow'\nexcluded_commands = ['acme-cli *']\n",
            Arc::clone(&control),
        );
        ok.excluded = Some(list.clone());
        SandboxControl::reload(&ok).await.expect("reload");
        assert!(list.matches("acme-cli x"));
        assert!(!list.matches("old x"));

        let mut bad = reloader(
            &home,
            "[sandbox]\nnetwork = 'sometimes'\n",
            Arc::clone(&control),
        );
        bad.excluded = Some(list.clone());
        SandboxControl::reload(&bad).await.expect_err("invalid");
        assert!(list.matches("acme-cli x"));
        control.close().await.expect("close");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn last_switch_owner_retires_the_seatbelt_private_tree() {
        let Some(fixture) = seatbelt_fixture() else {
            return;
        };
        let runtime = open_sandbox_runtime(&fixture.options, &CancellationToken::new()).await;
        let tmp = runtime
            .environment
            .as_ref()
            .expect("Seatbelt environment")
            .iter()
            .find_map(|entry| entry.strip_prefix("TMPDIR="))
            .map(PathBuf::from)
            .expect("private temp");
        let first = SandboxSwitch::new(runtime);
        let last = first.clone();
        drop(first);
        assert!(tmp.is_dir());
        drop(last);
        assert!(!tmp.exists());
    }

    /// A real Seatbelt runtime over `/usr/bin/sandbox-exec`, or `None` with a
    /// printed reason when the host cannot run it.
    #[cfg(target_os = "macos")]
    struct Seatbelt {
        workspace: TempDir,
        home: TempDir,
        options: OpenOptions,
    }

    #[cfg(target_os = "macos")]
    fn seatbelt_fixture() -> Option<Seatbelt> {
        use std::os::unix::fs::PermissionsExt as _;

        if let Some(reason) = otto_sandbox::seatbelt::driver::unavailable_reason() {
            otto_sandbox::seatbelt::driver::skip_seatbelt_test("seatbelt_fixture", &reason);
            return None;
        }
        let workspace = TempDir::new().expect("workspace");
        let home = TempDir::new().expect("home");
        let canonical = |dir: &TempDir| {
            std::fs::canonicalize(dir.path())
                .expect("canonical directory")
                .to_string_lossy()
                .into_owned()
        };
        let caches = std::path::Path::new(&canonical(&home)).join("Library/Caches");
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
                b"GH_TOKEN=token-value".to_vec(),
            ],
            provider_names: vec!["OTTO_API_KEY".to_string()],
            managed_worktrees: vec![canonical(&workspace)],
        };
        Some(Seatbelt {
            workspace,
            home,
            options,
        })
    }

    /// Runs `script` through the switch with `environment` and returns its
    /// stdout.
    #[cfg(target_os = "macos")]
    async fn run_in(
        control: &SandboxSwitch,
        workspace: &TempDir,
        environment: &[String],
        script: &str,
    ) -> String {
        let mut stdout = Vec::new();
        let (status, result) = control
            .execute(
                Request {
                    argv: vec!["/bin/sh".to_string(), "-c".to_string(), script.to_string()],
                    dir: std::fs::canonicalize(workspace.path()).expect("canonical workspace"),
                    env: environment.to_vec(),
                    ..Default::default()
                },
                Streams {
                    stdout: &mut stdout,
                    stderr: &mut Vec::new(),
                },
                &CancellationToken::new(),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(status.code, 0, "{script}");
        String::from_utf8_lossy(&stdout).into_owned()
    }

    /// The regression: every reload used to open a runtime with a new private
    /// tree, so the environment and redactions always differed and the reload
    /// was refused as an `allow_env` change.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_seatbelt_reload_reconfigures_in_place_and_keeps_the_environment() {
        let Some(fixture) = seatbelt_fixture() else {
            return;
        };
        let runtime = normalize_sandbox_runtime(
            open_sandbox_runtime(&fixture.options, &CancellationToken::new()).await,
        );
        assert!(runtime.info.bash_available, "{:?}", runtime.info);
        let control = SandboxSwitch::new(runtime);
        let (environment, redactions) = {
            let current = control.current.read().await;
            let runtime = current.as_ref().expect("runtime");
            (
                runtime.environment.clone().expect("environment"),
                runtime.redaction_values.clone(),
            )
        };
        let child_home = environment
            .iter()
            .find_map(|entry| entry.strip_prefix("HOME="))
            .expect("HOME entry");
        assert_eq!(child_home, fixture.options.home, "HOME is the host home");
        let private_temp = environment
            .iter()
            .find_map(|entry| entry.strip_prefix("TMPDIR="))
            .map(std::path::PathBuf::from)
            .expect("TMPDIR entry");
        assert!(private_temp.is_dir());
        let list = excluded(Arc::clone(&control), &[]);
        let path = fixture.home.path().join("config.toml");
        let reload_with = |config: &str| {
            std::fs::write(&path, config).expect("write config");
            SandboxReloader {
                control: Arc::clone(&control),
                config_path: path.clone(),
                explicit_config: true,
                driver_override: Some("seatbelt".to_string()),
                api_key_env: "OTTO_API_KEY".to_string(),
                reopen: fixture.options.clone(),
                cancel: CancellationToken::new(),
                excluded: Some(list.clone()),
            }
        };

        let reloader =
            reload_with("[sandbox]\nnetwork = 'allow'\nexcluded_commands = ['acme-cli *']\n");
        let info = SandboxControl::reload(&reloader).await.expect("reload");
        assert_eq!(
            info.network,
            otto_sandbox::info::SandboxNetwork::Allowed,
            "{info:?}"
        );
        assert_eq!(reloader.info(), info);
        assert_eq!(info.excluded_commands, Some(vec!["acme-cli *".into()]));
        {
            let current = control.current.read().await;
            let runtime = current.as_ref().expect("runtime");
            assert_eq!(runtime.environment.as_ref(), Some(&environment));
            assert_eq!(runtime.redaction_values, redactions);
        }
        let output = run_in(
            &control,
            &fixture.workspace,
            &environment,
            r#"printf reloaded > "$TMPDIR/probe" && cat "$TMPDIR/probe""#,
        )
        .await;
        assert_eq!(output, "reloaded");
        assert!(list.matches("acme-cli x"));

        let reloader = reload_with(
            "[sandbox]\nnetwork = 'allow'\nallow_env = ['GH_TOKEN']\nexcluded_commands = ['other *']\n",
        );
        let error = SandboxControl::reload(&reloader)
            .await
            .expect_err("an allow_env change is refused");
        assert_eq!(error, RELOAD_ENVIRONMENT);
        assert!(list.matches("acme-cli x"), "a failed reload keeps the list");
        assert_eq!(
            reloader.info(),
            info,
            "show the live rules, not the rejected file"
        );
        let output = run_in(&control, &fixture.workspace, &environment, "printf ok").await;
        assert_eq!(output, "ok");

        control.close().await.expect("close");
        assert!(
            !private_temp.exists(),
            "closing the switch removes the private tree"
        );
    }
}

#[cfg(test)]
mod reload_tests;
