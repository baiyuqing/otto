//! The resume command of the local terminal frontends, reported through
//! OSC 7577 so a supporting terminal can start `otto --resume <session file>`
//! again after the terminal server restarts.
//!
//! The frontends call [`ProgramResume::observe`] whenever the current session
//! may have changed, [`ProgramResume::observe_again`] when the process regains
//! the terminal and [`ProgramResume::end`] where the user ends the program.
//! Nothing here runs from `Drop`, a panic hook or a signal path: a record
//! must survive SIGHUP, SIGTERM and the loss of the terminal.

use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::osc7577::{Command, Reporter, Token};

/// The program name reported when the executable path cannot be reported.
const FALLBACK_PROGRAM: &str = "otto";

/// How the terminal names the program that starts this process again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    /// The running executable is the first `otto` on `PATH`: report the bare
    /// name, which is what a terminal's trust rule written as `otto` matches.
    OnPath,
    /// The running executable is not the one `PATH` resolves: report its path.
    Absolute(PathBuf),
    /// The path of the running executable is not known: report the bare name.
    Unknown,
}

impl Program {
    /// Compares the running executable with the first `otto` that is a
    /// regular executable file in a directory of `path_var`, following
    /// symlinks. Empty and relative entries and directories that do not exist
    /// are skipped. Both paths are canonicalized before the comparison.
    pub fn resolve(path_var: Option<&OsStr>, current_exe: Option<&Path>) -> Self {
        let Some(executable) = current_exe else {
            return Self::Unknown;
        };
        let on_path = path_var
            .and_then(first_otto_on_path)
            .and_then(|found| found.canonicalize().ok());
        match (on_path, executable.canonicalize()) {
            (Some(found), Ok(running)) if found == running => Self::OnPath,
            _ => Self::Absolute(executable.to_owned()),
        }
    }

    /// The first element of the reported command.
    fn name(&self) -> String {
        match self {
            Self::Absolute(path) => path
                .to_str()
                .filter(|path| path.starts_with('/') && !path.chars().any(char::is_control))
                .unwrap_or(FALLBACK_PROGRAM)
                .to_owned(),
            Self::OnPath | Self::Unknown => FALLBACK_PROGRAM.to_owned(),
        }
    }
}

fn first_otto_on_path(path_var: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(FALLBACK_PROGRAM))
        .find(|candidate| {
            std::fs::metadata(candidate).is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
}

/// How to start this process again, apart from the session file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// The program the command starts.
    pub program: Program,
    /// The workspace directory the new process starts in.
    pub directory: PathBuf,
    /// Whether the line REPL was selected with `--ui repl`. A selection by the
    /// `OTTO_UI` variable or the configuration file is not repeated.
    pub repl_flag: bool,
}

impl Launch {
    /// The command that resumes `session_file`, or `None` without a file.
    fn command(&self, session_file: &str) -> Option<Command> {
        if session_file.is_empty() {
            return None;
        }
        let mut argv = vec![
            self.program.name(),
            "--resume".to_owned(),
            session_file.to_owned(),
        ];
        if self.repl_flag {
            argv.extend(["--ui".to_owned(), "repl".to_owned()]);
        }
        Some(Command {
            argv,
            cwd: Some(self.directory.clone()),
        })
    }
}

/// Reports the resume command of one frontend. [`ProgramResume::default`] is
/// disabled and never writes.
#[derive(Debug)]
pub struct ProgramResume {
    reporter: Reporter,
    launch: Launch,
}

impl Default for ProgramResume {
    fn default() -> Self {
        Self::new(
            None,
            Launch {
                program: Program::Unknown,
                directory: PathBuf::new(),
                repl_flag: false,
            },
        )
    }
}

impl ProgramResume {
    /// `token` is `None` when the terminal did not announce support.
    pub fn new(token: Option<Token>, launch: Launch) -> Self {
        Self {
            reporter: Reporter::new(token),
            launch,
        }
    }

    /// Whether a report can still be written. A caller that would do work to
    /// find `session_file` checks this first.
    pub fn is_active(&self) -> bool {
        self.reporter.is_active()
    }

    /// Reports the command for `session_file` when it differs from the last
    /// report, and withdraws the earlier command when there is none.
    pub fn observe(&mut self, writer: &mut dyn Write, session_file: &str) {
        let wanted = self.launch.command(session_file);
        self.reporter.report(writer, wanted.as_ref());
    }

    /// Reports the command again, with a new time, after the process was
    /// continued from a suspend.
    pub fn observe_again(&mut self, writer: &mut dyn Write, session_file: &str) {
        let wanted = self.launch.command(session_file);
        self.reporter.report_again(writer, wanted.as_ref());
    }

    /// Withdraws the record because the user ended the program.
    pub fn end(&mut self, writer: &mut dyn Write) {
        self.reporter.end(writer);
    }
}

#[cfg(test)]
mod report_tests;
#[cfg(test)]
mod tests;
