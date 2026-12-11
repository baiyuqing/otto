//! Otto command line entry point.
//!
//! Everything the process does lives in `otto_app::run`, which takes its
//! stdio, environment and terminal state as arguments so the whole startup
//! path is reachable from tests. This file only binds those arguments to
//! real process state, turns SIGINT into one cancellation, and decides what
//! SIGTERM does through `otto_app::terminate::Terminate` (cancel and
//! migrate, cancel and exit, or die by the signal; see that module).

use std::io::IsTerminal;
use std::os::unix::ffi::OsStrExt;

use tokio_util::sync::CancellationToken;

use otto_app::terminate::{Action, Terminate, die_by_sigterm};

fn main() -> std::process::ExitCode {
    // SAFETY: main has not started any threads or children.
    #[cfg(feature = "env-encrypted-transcripts")]
    #[allow(unsafe_code)] // This call runs before the runtime starts.
    let passphrase = unsafe { otto_app::run::encrypted::take() };
    #[cfg(not(feature = "env-encrypted-transcripts"))]
    let passphrase = None;
    if !cfg!(feature = "env-encrypted-transcripts")
        && std::env::var_os(otto_app::run::encrypted::ENV).is_some()
    {
        eprintln!(
            "otto: transcript encryption is not available in this build; refusing to write plaintext"
        );
        return std::process::ExitCode::from(1);
    }
    // First, while the process has one thread: no child may inherit the token.
    otto_app::resume_token::capture();
    // The read-only trial must not construct a runtime or start signal tasks.
    let mut args = std::env::args_os().skip(1);
    if passphrase.is_none()
        && args.next().is_some_and(|arg| arg == "memory")
        && args.next().is_some_and(|arg| arg == "recall-trial")
    {
        let home = std::env::var_os("HOME");
        let code = otto_app::memory_command::recall_trial::run(
            args.next().is_some(),
            home.as_deref(),
            &mut std::io::stdout(),
            &mut std::io::stderr(),
        );
        return std::process::ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // Release builds abort on panic, so `Drop` cleanup does not run; see the module.
    otto_app::panic_cleanup::install();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("otto: start runtime: {error}");
            return std::process::ExitCode::from(1);
        }
    };
    let code = runtime.block_on(async_main(passphrase));
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}

async fn async_main(passphrase: Option<zeroize::Zeroizing<Vec<u8>>>) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let environment = std::env::vars_os()
        .map(|(name, value)| {
            let mut entry = name.as_bytes().to_vec();
            entry.push(b'=');
            entry.extend_from_slice(value.as_bytes());
            entry
        })
        .collect();

    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();

    let cancel = CancellationToken::new();
    // The REPL has no per-turn interrupt yet, so every SIGINT cancels the
    // process token.
    let signal_cancel = cancel.clone();
    tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            signal_cancel.cancel();
        }
    });

    let terminate = std::sync::Arc::new(Terminate::new());
    // Registration fails only when the signal cannot be installed at all
    // (already registered elsewhere in-process, or the platform refuses
    // it); skip SIGTERM handling in that case rather than fail startup,
    // matching how the old serve-only handler treated the same error.
    if let Ok(mut signals) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        let signal_cancel = cancel.clone();
        let signal_terminate = std::sync::Arc::clone(&terminate);
        tokio::spawn(async move {
            while signals.recv().await.is_some() {
                match signal_terminate
                    .on_signal(otto_runtime::failover::ownership::holds_writer_ownership())
                {
                    Action::Migrate | Action::Cancel => signal_cancel.cancel(),
                    Action::Die => die_by_sigterm(),
                    Action::Ignore => {}
                }
            }
        });
    }

    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    let code = otto_app::run::run_process(
        &args,
        Box::new(std::io::BufReader::new(std::io::stdin())),
        &mut stdout,
        &mut stderr,
        environment,
        terminal,
        &cancel,
        &terminate,
        None,
        passphrase,
    )
    .await;
    // A migration cancels the running turn through the same path SIGINT
    // uses, which `run` reports as exit code 130; once the migration itself
    // has completed (recorded, notified, MCP closed, lease released), that
    // cancellation was the successful outcome, not a failure, so report 0.
    // Any other code (for example 1, a close error) is kept.
    if terminate.migrating() && code == 130 {
        0
    } else {
        code
    }
}
