//! The composition root of Otto: builds a runnable agent from resolved
//! configuration. It assembles the provider client, the tool registry and its
//! sandbox, memory, skills, plugins, sub-agents, scheduled delivery, usage
//! and the system prompt.
//!
//! The session controller in `otto-controller` and the frontends build on this
//! crate. It must not depend on a frontend (`cli`, `tui`, `acp`, `server`,
//! `client`) or on `otto-controller`: the crate dependency test
//! `crate_dependencies` enforces that. Flag parsing, the REPL and process
//! lifecycle stay in `otto-cli`, which composes this crate with the
//! frontends. The ports live in `otto-core`, and their implementations in the
//! crates below this one.

/// Build version: `X.Y.Z+<12 hex>[.dirty]` from the git commit the binary was
/// built from, `X.Y.Z+<OTTO_GIT_HASH>` when git is unavailable and that
/// variable is set, or `X.Y.Z+unknown`. `+` starts SemVer build metadata.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("OTTO_BUILD_METADATA"));

pub mod approval_review;
pub mod boundary;
pub mod builder;
pub(crate) mod clock;
#[cfg(any(test, feature = "fault-injection"))]
pub mod faults;
/// Test support for this crate's tests and for the tests of dependent crates;
/// see the `test-support` feature.
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
pub mod mailbox_updates;
#[cfg(test)]
pub(crate) mod mcp_server_fixture_tests;
pub mod prompt;
pub mod sandbox_runtime;
pub mod sandbox_switch;
pub(crate) mod session_resources;
pub mod sidecar_mailbox;
pub mod startup;
pub mod storage;
pub mod task_control;
pub mod wiring;
pub(crate) mod workspace_context;

/// Returned when a session operation cannot run in the current boundary or
/// process; callers compare against it to tell this cause apart.
pub const SESSION_OPERATION_UNAVAILABLE: &str = "session operation is unavailable";
