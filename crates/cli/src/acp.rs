//! `otto acp`: composition and lifecycle around [`otto_acp::serve`].
//!
//! The composition root (`run.rs`) has already opened the workspace sandbox
//! and built the `Builder`; this module serves the connection, then closes
//! every session in the same order the REPL exit path uses: migrate (only
//! after a lease-holding SIGTERM), close MCP, close the controller, close the
//! sandbox.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use otto_config::resolve::Runtime;
use tokio_util::sync::CancellationToken;

use otto_acp as acp;
use otto_sandbox::control::SandboxControl;

use crate::session_retention::SessionRetention;

use super::terminate::Terminate;
use otto_assembly::builder::Builder;
use otto_assembly::sandbox_switch::{SandboxReloader, SandboxSwitch};

fn fail(stderr: &mut (dyn Write + Send), message: &str) -> i32 {
    let _ = writeln!(stderr, "otto: {message}");
    1
}

pub struct AcpOptions<'a> {
    pub builder: Arc<Builder>,
    pub runtime: Runtime,
    /// The canonical workspace.
    pub workspace: PathBuf,
    /// The process sandbox; [`run`] owns closing it.
    pub control: Arc<SandboxSwitch>,
    pub reloader: Option<Arc<SandboxReloader>>,
    /// Set to "serving" so a lease-less SIGTERM cancels instead of killing
    /// the process, and read afterwards to decide whether to migrate.
    pub terminate: &'a Terminate,
}

/// Serves ACP on `stdin`/`stdout` and returns the process exit code.
pub async fn run(
    options: AcpOptions<'_>,
    stdin: Box<dyn BufRead + Send + 'static>,
    stdout: &mut (dyn Write + Send),
    stderr: &mut (dyn Write + Send),
    cancel: &CancellationToken,
) -> i32 {
    let AcpOptions {
        builder,
        runtime,
        workspace,
        control,
        reloader,
        terminate,
    } = options;
    terminate.set_serve();
    let retention = SessionRetention::start(
        &builder.session_root,
        &builder.logger,
        builder.no_session,
        cancel,
    )
    .await;
    let config = acp::Config {
        builder,
        runtime,
        workspace,
        sandbox: reloader.map(|reloader| reloader as Arc<dyn SandboxControl>),
    };
    let controllers = acp::serve(config, stdin, stdout, cancel).await;
    cancel.cancel();
    if let Some(retention) = retention {
        retention.stop().await;
    }

    let mut close_error = None;
    for controller in controllers {
        if terminate.migrating() {
            for warning in controller.migrate().await {
                let _ = writeln!(stderr, "warning: {warning}");
            }
        }
        if let Err(message) = controller.close_session().await {
            close_error = Some(message);
        }
    }
    let sandbox_error = control.close().await.err();
    if let Some(message) = close_error {
        return fail(stderr, &format!("acp: {message}"));
    }
    if sandbox_error.is_some() {
        return fail(stderr, "close sandbox: sandbox runtime close failed");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminate::Action;
    use otto_assembly::sandbox_runtime::{OpenOptions, open_sandbox_runtime};

    #[test]
    fn fail_writes_the_message_and_returns_one() {
        let mut stderr = Vec::new();
        assert_eq!(fail(&mut stderr, "acp: closed"), 1);
        assert_eq!(stderr, b"otto: acp: closed\n");
    }

    #[tokio::test]
    async fn end_of_input_cancels_the_process_token_and_exits_zero() {
        let workspace = tempfile::tempdir().expect("workspace");
        let sessions = tempfile::tempdir().expect("sessions");
        let workspace_path = workspace.path().canonicalize().expect("canonical");
        let builder = otto_assembly::fixtures::builder(&workspace_path, sessions.path());
        let runtime = otto_assembly::fixtures::initial_runtime(&builder);
        // Opening with a cancelled token yields an unavailable runtime and
        // starts no process.
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let sandbox = open_sandbox_runtime(&OpenOptions::default(), &cancelled).await;
        let terminate = Terminate::new();
        let cancel = CancellationToken::new();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run(
            AcpOptions {
                builder: Arc::new(builder),
                runtime,
                workspace: workspace_path,
                control: SandboxSwitch::new(sandbox),
                reloader: None,
                terminate: &terminate,
            },
            Box::new(std::io::Cursor::new(Vec::new())),
            &mut stdout,
            &mut stderr,
            &cancel,
        )
        .await;
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&stderr));
        assert!(stderr.is_empty());
        assert!(cancel.is_cancelled());
        assert_eq!(terminate.on_signal(false), Action::Cancel);
    }
}
