//! Construction of the OSC 7577 resume reporter for the interactive frontends.

use std::path::PathBuf;

use crate::terminal::program_resume::{Launch, Program, ProgramResume};

/// The reporter for a local TUI or REPL, or a disabled one.
///
/// Reporting needs a token from the terminal and a terminal on stdin and
/// stdout. `repl_flag` is true when `--ui repl` selected the REPL; a selection
/// by `OTTO_UI` or the configuration file is not repeated in the command.
/// `workspace` is the canonical workspace directory, which is the directory
/// `otto --resume` has to start in.
pub(super) fn reporter(terminal: bool, repl_flag: bool, workspace: &str) -> ProgramResume {
    let token = if terminal {
        crate::resume_token::captured()
    } else {
        None
    };
    ProgramResume::new(
        token,
        Launch {
            program: Program::resolve(
                std::env::var_os("PATH").as_deref(),
                std::env::current_exe().ok().as_deref(),
            ),
            directory: PathBuf::from(workspace),
            repl_flag,
        },
    )
}
