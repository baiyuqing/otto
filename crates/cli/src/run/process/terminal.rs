//! Local frontend dispatch and shutdown for an activated session.

use std::io::{BufRead, Write};
use std::sync::Arc;

use otto_assembly::sandbox_switch::SandboxSwitch;
use otto_assembly::startup::{EnvironmentLookup, redact_with};
use otto_config::{resolve::Runtime, ui::ObserverBindings};
use otto_controller::Controller;
use otto_memory::client::Client;
use otto_redact::redactor::Redactor;
use otto_sandbox::Executor;
use tokio_util::sync::CancellationToken;

use super::super::{
    CliOptions, Frontend, Repl, StartupTrace, fail, program_resume, repl, spawn_mcp_runner_swap,
};
use crate::session_retention::SessionRetention;
use crate::terminate::Terminate;

#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    controller: Arc<Controller>,
    frontend: Frontend,
    background_mcp: bool,
    resolved: &Runtime,
    lookup: &EnvironmentLookup,
    startup_trace: &mut StartupTrace,
    terminal: bool,
    options: &CliOptions,
    workspace_path: &str,
    prompt: &str,
    observer: &ObserverBindings,
    stdin: Box<dyn BufRead + Send + 'static>,
    stdout: &mut (dyn Write + Send),
    stderr: &mut (dyn Write + Send),
    cancel: &CancellationToken,
    terminate: &Terminate,
    tail_redactor: &Redactor,
    control: &SandboxSwitch,
    approval_executor: Option<&Arc<Executor>>,
    memory_client: Option<&Arc<Client>>,
) -> i32 {
    // Only the frontend that *is* the agent in a Herdr pane reports: `otto
    // serve`, `--acp`, `--attach` and headless runs are not it. Reporting is
    // inert unless Herdr started this process.
    let herdr = match frontend {
        Frontend::Tui | Frontend::Repl => {
            otto_herdr::Config::from_environment(lookup).map(otto_herdr::Reporter::start)
        }
        _ => None,
    };
    if let Some(reporter) = &herdr {
        controller.install_herdr(Arc::clone(reporter));
    }
    let retention = if matches!(frontend, Frontend::Tui | Frontend::Repl) {
        let builder = controller.builder();
        SessionRetention::start(
            &builder.session_root,
            &builder.logger,
            builder.no_session,
            cancel,
        )
        .await
    } else {
        None
    };
    let schedule_worker = match (&frontend, controller.builder().schedule.clone()) {
        (Frontend::Repl | Frontend::Tui, Some(store)) => Some(tokio::spawn(
            otto_schedule::worker::Worker {
                store,
                run: Some(otto_schedule::worker::RunRole {
                    scope: otto_schedule::Scope::Terminal,
                    workspace: Some(controller.builder().workspace_path.clone()),
                    admit: None,
                    runner: Arc::new(otto_controller::scheduled::ControllerRunner(Arc::clone(
                        &controller,
                    ))),
                }),
                deliver: Some(otto_schedule::worker::DeliverRole {
                    scope: otto_schedule::Scope::Terminal,
                    sink: Arc::new(otto_controller::scheduled::NoticeSink(Arc::clone(
                        &controller,
                    ))),
                }),
                logger: Arc::clone(&controller.builder().logger),
            }
            .run(cancel.child_token()),
        )),
        _ => None,
    };
    let workflow_worker = match frontend {
        Frontend::Repl | Frontend::Tui => {
            otto_controller::workflow::spawn_worker(Arc::clone(&controller), cancel.child_token())
        }
        _ => None,
    };
    let mcp_swap = background_mcp.then(|| {
        spawn_mcp_runner_swap(
            Arc::clone(&controller),
            resolved.clone(),
            cancel.child_token(),
        )
    });

    startup_trace.finish_ready(stderr);

    let run_error = match frontend {
        Frontend::Once => {
            let mut console = if terminal {
                Repl::with_program_status(
                    &controller,
                    Box::new(&mut *stdout),
                    Box::new(&mut *stderr),
                )
            } else {
                Repl::new(&controller, Box::new(&mut *stdout), Box::new(&mut *stderr))
            };
            console.run_once(prompt, cancel).await
        }
        Frontend::Repl => {
            let repl_flag = options.ui.trim().eq_ignore_ascii_case("repl");
            let resume = program_resume::reporter(terminal, repl_flag, workspace_path);
            let console = if terminal {
                Repl::with_program_status(
                    &controller,
                    Box::new(&mut *stdout),
                    Box::new(&mut *stderr),
                )
            } else {
                Repl::new(&controller, Box::new(&mut *stdout), Box::new(&mut *stderr))
            };
            console.with_program_resume(resume).run(stdin, cancel).await
        }
        Frontend::Tui => {
            otto_tui::tui::run_with_observer_bindings(
                &controller,
                cancel,
                observer,
                program_resume::reporter(terminal, false, workspace_path),
            )
            .await
        }
    };

    let cancelled_before_exit = cancel.is_cancelled();
    let frontend_cancelled = matches!(run_error, Err(repl::Error::Cancelled));
    cancel.cancel();
    if let Some(task) = mcp_swap {
        task.abort();
    }
    if let Some(retention) = retention {
        retention.stop().await;
    }
    if let Some(task) = schedule_worker {
        let _ = task.await;
    }
    if let Some(task) = workflow_worker {
        let _ = task.await;
    }
    if terminate.migrating() {
        for warning in controller.migrate().await {
            let _ = writeln!(stderr, "warning: {warning}");
        }
    }
    if controller.builder().passphrase_transcripts() {
        // A new transcript is created on its first message, so its path is
        // known only now. Nothing is printed when no message was written.
        let path = controller.session_file_path();
        if !path.is_empty() {
            let _ = writeln!(stderr, "Encrypted transcript: {}", path.escape_debug());
        }
    }
    controller.close_resources().await;
    if let Some(reporter) = &herdr {
        // Tell Herdr this pane no longer holds an agent before the session
        // closes, so it keeps no stale row.
        reporter.release().await;
    }
    let controller_error = controller.close();
    let sandbox_error = control.close().await;
    let approval_error = approval_executor
        .map(|executor| executor.close())
        .transpose()
        .err();
    let memory_error = match memory_client {
        Some(client) => client.close(&CancellationToken::new()).await.err(),
        None => None,
    };
    if let Some(error) = memory_error {
        return fail(stderr, &format!("close memory: {error}"));
    }
    if let Err(message) = controller_error {
        return fail(
            stderr,
            &format!("close session: {}", redact_with(tail_redactor, &message)),
        );
    }
    if sandbox_error.is_err() || approval_error.is_some() {
        return fail(stderr, "close sandbox: sandbox runtime close failed");
    }
    if cancelled_before_exit || frontend_cancelled {
        return 130;
    }
    let Err(error) = run_error else {
        return 0;
    };
    if frontend == Frontend::Once {
        // `run_once` already rendered the error to stderr.
        return 1;
    }
    if repl::is_command_error(&error, "/new") {
        return fail(stderr, &redact_with(tail_redactor, &error.to_string()));
    }
    fail(
        stderr,
        &format!("REPL: {}", redact_with(tail_redactor, &error.to_string())),
    )
}
