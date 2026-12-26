use super::*;
use otto_sandbox::{DriverMode, NetworkMode, Settings};
use std::io::Cursor;
use tempfile::TempDir;

const PRESERVED: &str = "# preserved\n[providers.demo]\ntype = 'claude'\n";
const RULES: &str =
    "[sandbox]\nexcluded_commands = ['acme status']\ndeny_read_paths = ['~/synthetic']\n";

/// Drives the setup command through the process entry point so the dispatch
/// in [`crate::run::run`] is covered too.
#[tokio::test]
async fn setup_writes_only_on_save() {
    for (name, input, saved) in [
        ("save", "n\ny\nsave\n", true),
        ("cancel", "y\ny\ncancel\n", false),
        ("eof", "y\ny\n", false),
    ] {
        let home = TempDir::new().expect("home");
        let gh = home.path().join(".config/gh");
        std::fs::create_dir_all(&gh).expect("gh dir");
        let path = home.path().join("config.toml");
        let original = format!("{PRESERVED}{RULES}");
        std::fs::write(&path, &original).expect("write config");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = crate::run::run(
            &[
                "sandbox".to_string(),
                "setup".to_string(),
                "--config".to_string(),
                path.to_string_lossy().into_owned(),
            ],
            Box::new(Cursor::new(input.as_bytes().to_vec())),
            &mut stdout,
            &mut stderr,
            vec![format!("HOME={}", home.path().display()).into_bytes()],
            false,
            &CancellationToken::new(),
            &crate::terminate::Terminate::new(),
        )
        .await;
        assert_eq!(code, 0, "{name}: {}", String::from_utf8_lossy(&stderr));

        let config_text = std::fs::read_to_string(&path).expect("read back");
        if !saved {
            assert_eq!(config_text, original, "{name}: changed on cancel");
            continue;
        }
        let file = otto_config_store::load_required(&path).expect("load");
        assert_eq!(file.sandbox.network.as_deref(), Some("deny"), "{name}");
        assert_eq!(
            file.sandbox.read_paths,
            vec![
                std::fs::canonicalize(&gh)
                    .expect("canonical gh")
                    .to_string_lossy()
                    .into_owned()
            ],
            "{name}"
        );
        assert!(
            file.sandbox.allow_env.is_empty(),
            "{name}: {:?}",
            file.sandbox.allow_env
        );
        let out = String::from_utf8_lossy(&stdout).into_owned();
        assert!(out.contains("acme status") && out.contains("~/synthetic"));
        assert!(out.contains(otto_sandbox::info::SEATBELT_FILESYSTEM));
        assert!(!out.contains("Start Otto with"), "{name}: {out}");
        assert!(config_text.contains(PRESERVED), "{name}: {config_text}");
    }
}

#[tokio::test]
async fn setup_rejects_a_bad_command_line() {
    for args in [vec![], vec!["install"], vec!["setup", "--bogus", "x"]] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run(
            &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
            &mut Cursor::new(Vec::new()),
            &mut stdout,
            &mut stderr,
            &[],
            &HashMap::new(),
            &CancellationToken::new(),
        )
        .await;
        assert_eq!(code, 1, "{args:?}");
        assert_eq!(String::from_utf8_lossy(&stderr), format!("otto: {USAGE}\n"));
    }
}

#[tokio::test]
async fn setup_prints_the_usage_line_for_help() {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = run(
        &["setup".to_string(), "-h".to_string()],
        &mut Cursor::new(Vec::new()),
        &mut stdout,
        &mut stderr,
        &[],
        &HashMap::new(),
        &CancellationToken::new(),
    )
    .await;
    assert_eq!(code, 0);
    assert_eq!(String::from_utf8_lossy(&stdout), format!("{USAGE}\n"));
    assert!(stderr.is_empty());
}

/// Writes a `gh` shim whose `--version` exit code is `code`, and returns
/// the directory to put on the sandbox `PATH`.
fn gh_shim(home: &TempDir, code: i32) -> String {
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let script = bin.join("gh");
    std::fs::write(&script, format!("#!/bin/sh\nexit {code}\n")).expect("shim");
    let mut mode = std::fs::metadata(&script).expect("stat").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
    std::fs::set_permissions(&script, mode).expect("chmod");
    bin.to_string_lossy().into_owned()
}

/// Open options for an unconfined runtime: the `off` driver runs the
/// command directly, so these cases exercise the real probe script
/// offline instead of a stubbed exit code.
fn check_options(home: &TempDir, path: &str, config_dir: &str) -> OpenOptions {
    let workspace = std::fs::canonicalize(home.path())
        .expect("canonical home")
        .to_string_lossy()
        .into_owned();
    OpenOptions {
        settings: Settings {
            driver: DriverMode::Off,
            network: Some(NetworkMode::Allow),
            network_policy: Default::default(),
            read_paths: Vec::new(),
            deny_read_paths: Vec::new(),
            allow_env: vec!["GH_CONFIG_DIR".to_string()],
        },
        workspace: workspace.clone(),
        shell: "/bin/bash".to_string(),
        home: workspace.clone(),
        host_entries: vec![
            format!("PATH={path}").into_bytes(),
            format!("GH_CONFIG_DIR={config_dir}").into_bytes(),
        ],
        provider_names: vec!["OTTO_API_KEY".to_string()],
        managed_worktrees: vec![workspace.clone()],
    }
}

async fn run_check(options: OpenOptions, github: bool) -> String {
    let mut stdout = Vec::new();
    check(
        |options, cancel| async move { open_sandbox_runtime(&options, &cancel).await },
        options,
        github,
        &mut stdout,
        &CancellationToken::new(),
    )
    .await;
    String::from_utf8_lossy(&stdout).into_owned()
}

/// The unconfined driver runs the real probe against a `gh` shim, which
/// pins the script and the exit codes together.
#[tokio::test]
async fn check_reports_a_startup_failure() {
    let home = TempDir::new().expect("home");
    let mut options = check_options(&home, "/usr/bin:/bin", home.path().to_str().unwrap());
    options.workspace = home.path().join("missing").to_string_lossy().into_owned();
    assert!(
        run_check(options, true)
            .await
            .contains("Sandbox startup failed"),
        "expected a startup failure"
    );
}

#[tokio::test]
async fn check_reports_success() {
    let home = TempDir::new().expect("home");
    let bin = gh_shim(&home, 0);
    let config_dir = std::fs::canonicalize(home.path()).expect("canonical");
    let options = check_options(
        &home,
        &format!("{bin}:/usr/bin:/bin"),
        &config_dir.to_string_lossy(),
    );
    assert!(
        run_check(options, true)
            .await
            .contains("authentication and network connectivity were not tested")
    );
}

#[tokio::test]
async fn check_reports_a_missing_github_cli() {
    let home = TempDir::new().expect("home");
    let config_dir = std::fs::canonicalize(home.path()).expect("canonical");
    // An empty PATH cannot resolve `gh`, so the probe stops at exit 20.
    let options = check_options(&home, "", &config_dir.to_string_lossy());
    assert!(
        run_check(options, true)
            .await
            .contains("not on the sandbox PATH"),
        "expected the missing-gh message"
    );
}

#[tokio::test]
async fn check_reports_an_unreadable_configuration_directory() {
    let home = TempDir::new().expect("home");
    let bin = gh_shim(&home, 0);
    let missing = home.path().join("missing");
    let options = check_options(
        &home,
        &format!("{bin}:/usr/bin:/bin"),
        &missing.to_string_lossy(),
    );
    assert!(
        run_check(options, true)
            .await
            .contains("not readable inside the sandbox")
    );
}

#[tokio::test]
async fn check_reports_any_other_failure() {
    let home = TempDir::new().expect("home");
    let bin = gh_shim(&home, 1);
    let config_dir = std::fs::canonicalize(home.path()).expect("canonical");
    let options = check_options(
        &home,
        &format!("{bin}:/usr/bin:/bin"),
        &config_dir.to_string_lossy(),
    );
    assert!(
        run_check(options, true)
            .await
            .contains("does not by itself establish")
    );
}

#[test]
fn save_refuses_a_concurrent_edit_and_a_symlink() {
    let directory = TempDir::new().expect("dir");
    let path = directory.path().join("config.toml");
    std::fs::write(&path, b"changed").expect("write");
    assert_eq!(
        otto_config_store::write_bytes(&path, b"old", b"new"),
        Err("the configuration changed on disk; rerun to apply this change")
    );
    let link = directory.path().join("link");
    std::os::unix::fs::symlink(&path, &link).expect("symlink");
    assert_eq!(
        otto_config_store::write_bytes(&link, b"changed", b"new"),
        Err("configuration must be a regular file, not a symlink")
    );
    assert_eq!(std::fs::read(&path).expect("read"), b"changed");
}

#[test]
fn quoting_helpers_render_paths_lists_and_shell_words() {
    assert_eq!(quote("/tmp/a b"), "\"/tmp/a b\"");
    assert_eq!(quote("say \"hi\"\n"), "\"say \\\"hi\\\"\\n\"");
    assert_eq!(quote_list(&[]), "[]");
    assert_eq!(
        quote_list(&["/a".to_string(), "/b".to_string()]),
        "[\"/a\" \"/b\"]"
    );
}

/// Runs `otto sandbox setup` with `HOME` set to `home`.
async fn setup(
    home: &TempDir,
    flags: &[&str],
    input: &str,
    host_entries: &[Vec<u8>],
) -> (i32, String, String) {
    let mut args = vec!["setup".to_string()];
    args.extend(flags.iter().map(|flag| (*flag).to_string()));
    let lookup = HashMap::from([(
        "HOME".to_string(),
        home.path().to_string_lossy().into_owned(),
    )]);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = run(
        &args,
        &mut Cursor::new(input.as_bytes().to_vec()),
        &mut stdout,
        &mut stderr,
        host_entries,
        &lookup,
        &CancellationToken::new(),
    )
    .await;
    (
        code,
        String::from_utf8(stdout).expect("stdout"),
        String::from_utf8(stderr).expect("stderr"),
    )
}

#[tokio::test]
async fn setup_rejects_a_flag_name_without_a_dash() {
    let home = TempDir::new().expect("home");
    let path = home.path().join("other.toml");
    let (code, stdout, stderr) = setup(&home, &["config", &path.to_string_lossy()], "", &[]).await;
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(stderr, format!("otto: {USAGE}\n"));
}

#[tokio::test]
async fn setup_starts_from_defaults_when_the_configuration_is_missing() {
    let home = TempDir::new().expect("home");
    let path = home.path().join(".config/otto/config.toml");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("config dir");
    // Empty answers take the defaults: network allowed, no GitHub access.
    let (code, stdout, stderr) = setup(&home, &[], "\n\nsave\n", &[]).await;
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("Allow network access? [Y/n]: "), "{stdout}");
    assert!(!stdout.contains("Enter yes or no."), "{stdout}");
    assert!(stdout.contains("Saved."), "{stdout}");
    let file = otto_config_store::load_required(&path).expect("saved configuration");
    assert_eq!(file.sandbox.network.as_deref(), Some("allow"));
}

#[tokio::test]
async fn setup_reports_a_configuration_it_cannot_read() {
    let home = TempDir::new().expect("home");
    // Reading a directory fails with an error other than `NotFound`.
    let directory = home.path().to_string_lossy().into_owned();
    let (code, stdout, stderr) = setup(&home, &["--config", &directory], "", &[]).await;
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(stderr, "otto: cannot read configuration\n");
}

#[tokio::test]
async fn setup_offers_the_configured_network_mode_and_reports_cancellation() {
    let home = TempDir::new().expect("home");
    let path = home.path().join("config.toml");
    let original = "[sandbox]\nnetwork = \"deny\"\n";
    std::fs::write(&path, original).expect("write config");
    let config = path.to_string_lossy().into_owned();
    for answer in ["cancel\n", "\n"] {
        let (code, stdout, stderr) =
            setup(&home, &["--config", &config], &format!("\n\n{answer}"), &[]).await;
        assert_eq!(code, 0, "{stderr}");
        assert!(stdout.contains("Allow network access? [y/N]: "), "{stdout}");
        assert!(stdout.contains("Network: deny"), "{stdout}");
        assert!(
            stdout.ends_with("Cancelled; configuration unchanged.\n"),
            "{stdout}"
        );
    }
    assert_eq!(std::fs::read_to_string(&path).expect("config"), original);
}

/// `check` runs the GitHub CLI probe under Seatbelt with the selected
/// directory in `GH_CONFIG_DIR`, in place of the host's value.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn setup_check_passes_the_selected_github_directory_to_the_probe() {
    let home = TempDir::new().expect("home");
    std::fs::create_dir_all(home.path().join(".config/gh")).expect("gh dir");
    // The Seatbelt private tree is created under `$HOME/Library/Caches`.
    std::fs::create_dir_all(home.path().join("Library/Caches")).expect("cache base");
    // The workspace must not contain that private tree.
    let workspace = TempDir::new().expect("workspace");
    let config = home.path().join("config.toml");
    let bin = gh_shim(&workspace, 0);
    let host_entries = vec![
        format!("PATH={bin}:/usr/bin:/bin").into_bytes(),
        format!("HOME={}", home.path().display()).into_bytes(),
        b"GH_CONFIG_DIR=/nonexistent/gh".to_vec(),
    ];
    // The variable is passed whether or not the configuration allows it.
    for allow_env in ["SYNTHETIC_NAME", "GH_CONFIG_DIR"] {
        std::fs::write(
            &config,
            format!("[sandbox]\nallow_env = [\"{allow_env}\"]\n"),
        )
        .expect("write config");
        let (code, stdout, stderr) = setup(
            &home,
            &[
                "--config",
                &config.to_string_lossy(),
                "--cwd",
                &workspace.path().to_string_lossy(),
            ],
            "n\ny\ncheck\ncancel\n",
            &host_entries,
        )
        .await;
        assert_eq!(code, 0, "{stderr}");
        if let Some(reason) = otto_sandbox::seatbelt::driver::unavailable_reason() {
            assert!(stdout.contains("Sandbox startup failed"), "{stdout}");
            otto_sandbox::seatbelt::driver::skip_seatbelt_test(
                "setup_check_passes_the_selected_github_directory_to_the_probe",
                &reason,
            );
            return;
        }
        assert!(stdout.contains("Sandbox check passed."), "{stdout}");
    }
}
