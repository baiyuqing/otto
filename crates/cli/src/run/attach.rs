//! The `--attach` clients: ACP and TUI against a running `otto serve` socket.

use super::*;

/// Attaches to the `otto serve` socket and returns the client's exit code.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_attach(
    options: &CliOptions,
    loaded: &startup::Loaded,
    configured: &startup::Configured,
    storage: &otto_assembly::storage::Storage,
    workspace_path: &str,
    terminal: bool,
    stdin: Box<dyn BufRead + Send + 'static>,
    stdout: &mut (dyn Write + Send),
    stderr: &mut (dyn Write + Send),
    cancel: &CancellationToken,
) -> i32 {
    // Neither client builds a provider runtime or opens a sandbox or
    // session: both use the `otto serve` on the socket, which is
    // `--socket`, `[server].socket` or the default, never a TCP address.
    let mut file = loaded.config.clone();
    file.server.listen.clear();
    let socket = resolve_server(&file, &configured.environment, &options.socket, "")
        .map_err(|error| error.to_string())
        .and_then(|server| std::path::absolute(&server.socket).map_err(|error| error.to_string()));
    let socket = match socket {
        Ok(socket) => socket,
        Err(message) => return fail(stderr, &loaded.boundary.redact(&message)),
    };
    if !options.acp && !terminal {
        return fail(stderr, "--attach requires terminal stdin and stdout");
    }
    let schedule = startup::open_schedule(storage, &loaded.home, &mut *stderr);
    if options.acp {
        return otto_acp::attach::run(
            &socket,
            PathBuf::from(workspace_path),
            schedule,
            Arc::new(otto_log::Logger::stderr()),
            stdin,
            stdout,
            stderr,
            cancel,
        )
        .await;
    }
    let start = if options.continue_last {
        otto_tui::tui::attach::Start::Continue
    } else if !options.resume_path.is_empty() {
        otto_tui::tui::attach::Start::Resume(options.resume_path.clone())
    } else {
        otto_tui::tui::attach::Start::New
    };
    otto_tui::tui::attach::run_with_client_settings(
        &socket,
        workspace_path,
        start,
        schedule,
        cancel,
        stderr,
        &loaded.config.ui.observer,
        Some(otto_sandbox::read_denylist::ReadDenylist::new(
            loaded.home.clone(),
            loaded.config.sandbox.deny_read_paths.clone(),
        )),
    )
    .await
}
