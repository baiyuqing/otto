//! Application layer of Otto. `runtime` assembles one runnable agent from
//! resolved configuration, and `app` is the session lifecycle controller and
//! the capability contracts shared by the frontends. The ports live in
//! `otto-core`, and their implementations in the crates below this one.

/// Build version: `X.Y.Z+<12 hex>[.dirty]` from the git commit the binary was
/// built from, `X.Y.Z+<OTTO_GIT_HASH>` when git is unavailable and that
/// variable is set, or `X.Y.Z+unknown`. `+` starts SemVer build metadata.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("OTTO_BUILD_METADATA"));

pub mod app;
#[cfg(any(test, feature = "fault-injection"))]
pub mod faults;
/// Test support for this crate's tests and for the tests of dependent crates;
/// see the `test-support` feature.
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
mod random;
pub mod runtime;
