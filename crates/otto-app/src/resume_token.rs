//! The OSC 7577 token, taken out of the process environment at startup.
//!
//! A terminal that supports the Program Resume Protocol announces it with the
//! `OSC7577_TOKEN` environment variable. Whoever holds the token can register
//! a command that the terminal later runs with the user's full rights, so no
//! program Otto starts (sandboxed Bash, hooks, MCP servers, plugins, editors)
//! may inherit it. [`capture`] reads the variable and removes it from the
//! process environment before any thread exists, which covers every spawn
//! site without auditing each one. The value is kept in a process-wide cell
//! because [`crate::run::run`] and `run_with_extensions` take their
//! environment as a list of entries and are public entry points; adding a
//! parameter for the token would change both signatures and every caller.

use std::sync::OnceLock;

use otto_platform::program_resume::{TOKEN_VARIABLE, Token};

static TOKEN: OnceLock<Option<Token>> = OnceLock::new();

/// Reads and removes `OSC7577_TOKEN`. Call once, first in `main`, before the
/// runtime or any other thread exists. A value that is not a valid token
/// counts as "not supported" and is removed as well. A second call keeps the
/// first result.
#[allow(unsafe_code)]
pub fn capture() {
    let token = std::env::var_os(TOKEN_VARIABLE)
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(Token::parse);
    // SAFETY: `main` calls this before it builds the tokio runtime or spawns a
    // thread, so no other thread can read or write the environment while it
    // changes.
    unsafe { std::env::remove_var(TOKEN_VARIABLE) };
    let _ = TOKEN.set(token);
}

/// The token captured by [`capture`], or `None` when the terminal did not
/// announce support or [`capture`] was not called (library use, tests).
pub fn captured() -> Option<Token> {
    TOKEN.get().cloned().flatten()
}
