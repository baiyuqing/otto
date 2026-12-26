//! `otto sandbox setup`: the interactive sandbox permission editor.
//!
//! It is dispatched before the main flag set is parsed, because its argument
//! grammar is its own, and it builds no provider, session or controller: it
//! reads the configuration file, asks two questions, and rewrites only the
//! `[sandbox]` table through [`otto_config::update_sandbox`].
//!
//! Safety: the file is written by rename from a sibling temporary file, and
//! only when the bytes on disk still match what setup read. A configuration
//! path that is not a regular file is refused rather than followed, so a
//! symlink planted during the prompts cannot redirect the write.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use otto_config::{SandboxNetworkMode, resolve_sandbox, update_sandbox};
use tokio_util::sync::CancellationToken;

use otto_sandbox::{CommandExecutor, Request, Streams};

use super::run::{fail, sandbox_provider_environment_names};
use otto_assembly::sandbox_runtime::{
    OpenOptions, SandboxRuntime, open_sandbox_runtime, settings_from_config,
};
use otto_config_store::sandbox_edit::quote;
use otto_fs::canonical_directory;

const USAGE: &str = "usage: otto sandbox setup [--config PATH] [--cwd PATH]";

/// How long the optional `check` step may take.
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

/// The probe `check` runs when GitHub CLI access was requested. The exit codes
/// are the vocabulary [`report_check`] reads.
const GH_PROBE: &str = r#"command -v gh >/dev/null || exit 20; test -d "$GH_CONFIG_DIR" && test -r "$GH_CONFIG_DIR" || exit 21; gh --version >/dev/null 2>&1 || exit 22"#;

/// What the subcommand's own flags resolved to.
struct Flags {
    config_path: String,
    cwd: String,
}

/// The two flags this command defines: `--name value` and `--name=value`, one
/// leading dash or two, with `-h`/`-help` asking for the usage line and
/// anything else rejected.
fn parse_flags(args: &[String]) -> Result<Option<Flags>, ()> {
    let mut flags = Flags {
        config_path: String::new(),
        cwd: ".".to_string(),
    };
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        // Parsing stops at the first non-flag argument, which this command
        // rejects either way.
        if !argument.starts_with('-') || argument == "-" || argument == "--" {
            return Err(());
        }
        let (name, inline) = match argument.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (argument, None),
        };
        let name = name.trim_start_matches('-');
        if matches!(name, "h" | "help") {
            return Ok(None);
        }
        if !matches!(name, "config" | "cwd") {
            return Err(());
        }
        let value = match inline {
            Some(value) => value,
            None => {
                index += 1;
                args.get(index).cloned().ok_or(())?
            }
        };
        if name == "config" {
            flags.config_path = value;
        } else {
            flags.cwd = value;
        }
        index += 1;
    }
    Ok(Some(flags))
}

/// Runs `otto sandbox ...` and returns its exit code.
pub async fn run(
    args: &[String],
    stdin: &mut (dyn BufRead + Send),
    stdout: &mut (dyn Write + Send),
    stderr: &mut (dyn Write + Send),
    host_entries: &[Vec<u8>],
    lookup: &HashMap<String, String>,
    cancel: &CancellationToken,
) -> i32 {
    if args.first().map(String::as_str) != Some("setup") {
        return fail(stderr, USAGE);
    }
    let flags = match parse_flags(&args[1..]) {
        Ok(Some(flags)) => flags,
        Ok(None) => {
            let _ = writeln!(stdout, "{USAGE}");
            return 0;
        }
        Err(()) => return fail(stderr, USAGE),
    };
    let Ok(home) = super::run::resolve_home(lookup) else {
        return fail(stderr, "cannot resolve home directory");
    };
    let path: PathBuf = match flags.config_path.is_empty() {
        true => [&home, ".config", "otto", "config.toml"].iter().collect(),
        false => PathBuf::from(&flags.config_path),
    };
    let Ok(path) = std::path::absolute(&path) else {
        return fail(stderr, "invalid configuration path");
    };
    let original = match std::fs::read(&path) {
        Ok(content) => Some(content),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return fail(stderr, "cannot read configuration"),
    };
    let file = match &original {
        None => otto_config::File::default(),
        Some(_) => match otto_config_store::load_required(&path) {
            Ok(file) => file,
            Err(_) => return fail(stderr, "configuration is invalid; no changes made"),
        },
    };
    let original = original.unwrap_or_default();
    let Ok(workspace) = canonical_directory(Path::new(&flags.cwd)) else {
        return fail(stderr, "workspace is unavailable");
    };
    let workspace = workspace.to_string_lossy().into_owned();
    let Ok(settings) = resolve_sandbox(&file.sandbox, None) else {
        return fail(stderr, "sandbox configuration is invalid");
    };

    let _ = write!(
        stdout,
        "Sandbox setup for {}\nProposed Seatbelt policy (not yet applied):\n{}\nExisting extra permissions are retained.\n",
        quote(&workspace),
        otto_sandbox::info::SEATBELT_FILESYSTEM
    );
    let Some(network_mode) = ask_network(stdin, stdout, settings.network) else {
        return 0;
    };
    let Some(github) = ask(stdin, stdout, "Add GitHub CLI access?", false) else {
        return 0;
    };

    let mut proposed = file.sandbox.clone();
    proposed.driver = Some("auto".to_string());
    proposed.network = Some(network_mode.to_string());
    let mut gh_dir = String::new();
    if github {
        let configured = lookup.get("GH_CONFIG_DIR").cloned().unwrap_or_default();
        let candidate: PathBuf = match configured.is_empty() {
            true => [&home, ".config", "gh"].iter().collect(),
            false => PathBuf::from(&configured),
        };
        if !candidate.is_absolute() {
            return fail(
                stderr,
                "GH_CONFIG_DIR must be an absolute directory; no changes made",
            );
        }
        let Ok(resolved) = canonical_directory(&candidate) else {
            return fail(
                stderr,
                "GitHub configuration directory is missing; run gh auth login outside Otto, then retry (set GH_CONFIG_DIR for a custom location)",
            );
        };
        gh_dir = resolved.to_string_lossy().into_owned();
        if !proposed.read_paths.contains(&gh_dir) {
            proposed.read_paths.push(gh_dir.clone());
        }
        let _ = writeln!(
            stdout,
            "GitHub CLI access may expose saved GitHub credentials to shell commands. Network access allows those commands to send data externally."
        );
    }
    if network_mode == "filtered" {
        let _ = writeln!(
            stdout,
            "Filtered networking uses [sandbox.network_policy]. Restart to change modes; reload to apply rule edits."
        );
    }
    let updated = match update_sandbox(&original, &proposed) {
        Ok(updated) => updated,
        Err(error) => return fail(stderr, &error.to_string()),
    };
    let _ = write!(
        stdout,
        "\nConfiguration: {} (applies to future Otto processes using this file)\nDriver: auto (Seatbelt)\nNetwork: {network_mode}\n\
        Read exceptions: {}\nAdditional denied paths: {}\nCommands run outside Seatbelt: {}\nAllowed environment names: {}\n",
        quote(&path.to_string_lossy()),
        quote_list(&proposed.read_paths),
        quote_list(&proposed.deny_read_paths),
        quote_list(&proposed.excluded_commands),
        quote_list(&proposed.allow_env)
    );

    loop {
        let _ = write!(stdout, "[check / save / cancel] (cancel): ");
        let Some(answer) = read_line(stdin, stdout) else {
            return 0;
        };
        match answer.as_str() {
            "" | "cancel" => {
                let _ = writeln!(stdout, "Cancelled; configuration unchanged.");
                return 0;
            }
            "check" => {
                let mut check_entries = host_entries.to_vec();
                if github {
                    check_entries.retain(|entry| !entry.starts_with(b"GH_CONFIG_DIR="));
                    check_entries.push(format!("GH_CONFIG_DIR={gh_dir}").into_bytes());
                }
                // This error is ignored: the same table already resolved above,
                // so only a caller-visible change could fail here.
                let Ok(resolved) = resolve_sandbox(&proposed, None) else {
                    continue;
                };
                // The probe reads the directory through this variable; the saved
                // configuration does not pass it to commands.
                let mut settings = settings_from_config(&resolved);
                if github
                    && !settings
                        .allow_env
                        .iter()
                        .any(|name| name == "GH_CONFIG_DIR")
                {
                    settings.allow_env.push("GH_CONFIG_DIR".to_string());
                }
                let options = OpenOptions {
                    settings,
                    workspace: workspace.clone(),
                    shell: "/bin/bash".to_string(),
                    home: home.clone(),
                    host_entries: check_entries,
                    provider_names: sandbox_provider_environment_names(&file, ""),
                    managed_worktrees: vec![workspace.clone()],
                };
                check(
                    |options, cancel| async move { open_sandbox_runtime(&options, &cancel).await },
                    options,
                    github,
                    stdout,
                    cancel,
                )
                .await;
            }
            "save" => {
                if let Err(message) = otto_config_store::write_bytes(&path, &original, &updated) {
                    return fail(stderr, &format!("cannot save configuration: {message}"));
                }
                let _ = writeln!(stdout, "Saved. Restart Otto to apply these permissions.");
                return 0;
            }
            _ => {
                let _ = writeln!(stdout, "Enter check, save, or cancel.");
            }
        }
    }
}

/// Retains the yes/no setup answers and supports an explicit filtered choice.
fn ask_network(
    stdin: &mut dyn BufRead,
    stdout: &mut (dyn Write + Send),
    current: SandboxNetworkMode,
) -> Option<&'static str> {
    let (prompt, default) = match current {
        SandboxNetworkMode::Allow => ("Allow network access? [Y/n]: ", "allow"),
        SandboxNetworkMode::Deny => ("Allow network access? [y/N]: ", "deny"),
        SandboxNetworkMode::Filtered => ("Allow network access? [y/n/Filtered]: ", "filtered"),
    };
    let _ = writeln!(
        stdout,
        "Enter 'filtered' to use the sandbox network policy."
    );
    loop {
        let _ = write!(stdout, "{prompt}");
        match read_line(stdin, stdout)?.as_str() {
            "" => return Some(default),
            "y" | "yes" | "allow" => return Some("allow"),
            "n" | "no" | "deny" => return Some("deny"),
            "filtered" => return Some("filtered"),
            _ => {
                let _ = writeln!(stdout, "Enter yes, no, or filtered.");
            }
        }
    }
}

/// Prompts until the answer parses, returning `None` at end of input.
fn ask(
    stdin: &mut dyn BufRead,
    stdout: &mut (dyn Write + Send),
    prompt: &str,
    default_yes: bool,
) -> Option<bool> {
    let suffix = if default_yes { " [Y/n]: " } else { " [y/N]: " };
    loop {
        let _ = write!(stdout, "{prompt}{suffix}");
        match read_line(stdin, stdout)?.as_str() {
            "" => return Some(default_yes),
            "y" | "yes" => return Some(true),
            "n" | "no" => return Some(false),
            _ => {
                let _ = writeln!(stdout, "Enter yes or no.");
            }
        }
    }
}

/// One lowercased, trimmed line, or `None` at end of input.
fn read_line(stdin: &mut dyn BufRead, stdout: &mut (dyn Write + Send)) -> Option<String> {
    stdout.flush().ok()?;
    let mut line = String::new();
    match stdin.read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_lowercase()),
    }
}

/// Opens the proposed sandbox and reports whether a command runs inside it.
///
/// `open` is a parameter because the real opener starts Seatbelt, which no
/// offline test may depend on.
async fn check<F, Fut>(
    open: F,
    options: OpenOptions,
    github: bool,
    stdout: &mut (dyn Write + Send),
    cancel: &CancellationToken,
) where
    F: FnOnce(OpenOptions, CancellationToken) -> Fut,
    Fut: Future<Output = SandboxRuntime>,
{
    // The whole check is bounded by a child token a timer cancels, which the
    // executor honours the same way it honours process cancellation.
    let deadline = cancel.child_token();
    let timer = {
        let deadline = deadline.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(CHECK_TIMEOUT) => deadline.cancel(),
                _ = deadline.cancelled() => {}
            }
        })
    };

    let workspace = PathBuf::from(&options.workspace);
    let runtime = open(options, deadline.clone()).await;
    report_check(&runtime, &workspace, github, stdout, &deadline).await;
    if runtime.close().is_err() {
        let _ = writeln!(stdout, "Sandbox cleanup failed.");
    }

    deadline.cancel();
    let _ = timer.await;
}

/// The body of [`check`], split out so the close above always runs.
async fn report_check(
    runtime: &SandboxRuntime,
    workspace: &Path,
    github: bool,
    stdout: &mut (dyn Write + Send),
    cancel: &CancellationToken,
) {
    let Some(executor) = runtime
        .executor
        .as_ref()
        .filter(|_| runtime.info.bash_available)
    else {
        let _ = writeln!(
            stdout,
            "Sandbox startup failed ({}). Check read paths and Seatbelt availability; permissions were not widened.",
            runtime.info.reason.as_str()
        );
        return;
    };
    let command = if github { GH_PROBE } else { "true" };
    let (status, result) = executor
        .execute(
            Request {
                argv: vec![
                    "/bin/bash".to_string(),
                    "-c".to_string(),
                    command.to_string(),
                ],
                dir: workspace.to_path_buf(),
                env: runtime.environment.clone().unwrap_or_default(),
                ..Default::default()
            },
            Streams {
                stdout: &mut std::io::sink(),
                stderr: &mut std::io::sink(),
            },
            cancel,
        )
        .await;
    if result.is_err() {
        let _ = writeln!(stdout, "Sandbox check could not execute or timed out.");
        return;
    }
    let message = match status.code {
        0 => {
            "Sandbox check passed. GitHub authentication and network connectivity were not tested."
        }
        20 => "GitHub CLI is not on the sandbox PATH. Install gh or check PATH.",
        21 => "GitHub configuration directory is not readable inside the sandbox.",
        _ => {
            "Command failed inside the sandbox. This does not by itself establish a permission or authentication problem."
        }
    };
    let _ = writeln!(stdout, "{message}");
}

/// Quoted values, space separated inside brackets.
fn quote_list(values: &[String]) -> String {
    let quoted: Vec<String> = values.iter().map(|value| quote(value)).collect();
    format!("[{}]", quoted.join(" "))
}

#[cfg(test)]
mod tests;
