//! The optional sandbox-reload capability.
//!
//! The composition root owns exactly one sandbox, so every
//! session controller built from it reports the same live state rather than
//! the value captured at startup.
//!
//! Ownership: the implementation is `otto_assembly::sandbox_switch::SandboxReloader`,
//! built by the composition root in `otto_assembly::startup` and shared by the REPL,
//! the TUI, and `otto serve`. A process whose bash never came up
//! gets no control at all, so `/sandbox reload` reports
//! `SANDBOX_RELOAD_UNAVAILABLE` rather
//! than a failure with nothing to re-point.

use crate::info::SandboxInfo;
use crate::read_denylist::ReadDenylist;
#[cfg(any(test, feature = "test-support"))]
use std::sync::{Arc, Mutex};

/// Reads the live sandbox state and replaces it.
///
/// Concurrency: `info` is called while a controller holds its own lock, so an
/// implementation must not block on a reload in progress.
#[async_trait::async_trait]
pub trait SandboxControl: Send + Sync {
    /// The sandbox state now in effect.
    fn info(&self) -> SandboxInfo;

    /// Re-reads the sandbox configuration and applies it, returning the state
    /// that is now in effect. On failure the previous sandbox stays in force
    /// and the message says why. A replacement already published returns
    /// `Ok` even if retiring the old runtime failed; the receipt flags that
    /// cleanup warning so a caller does not undo the accepted configuration.
    async fn reload(&self) -> Result<SandboxInfo, String>;

    /// Snapshot of the live filtered policy. Unavailable during a reload.
    fn network_policy(&self) -> Option<crate::network::NetworkPolicy> {
        None
    }

    /// The read denylist in effect, `None` when no Seatbelt sandbox runs.
    fn read_denylist(&self) -> Option<ReadDenylist> {
        None
    }
}

/// The sandbox-reload capability without a sandbox: it counts the reloads and
/// answers with whatever the test asked for.
#[cfg(any(test, feature = "test-support"))]
pub struct FakeSandbox {
    pub info: SandboxInfo,
    pub reloaded: SandboxInfo,
    pub failure: Option<String>,
    pub calls: Arc<Mutex<usize>>,
    /// Returned by `read_denylist`; `None` models a sandbox without one.
    pub read_denylist: Option<ReadDenylist>,
}

#[cfg(any(test, feature = "test-support"))]
impl FakeSandbox {
    /// A control that reports `info` and returns `reloaded`, or `failure`.
    pub fn new(
        info: SandboxInfo,
        reloaded: SandboxInfo,
        failure: Option<&str>,
    ) -> (Arc<Self>, Arc<Mutex<usize>>) {
        let calls = Arc::new(Mutex::new(0));
        let control = Arc::new(Self {
            info,
            reloaded,
            failure: failure.map(str::to_string),
            calls: Arc::clone(&calls),
            read_denylist: None,
        });
        (control, calls)
    }

    /// Like [`FakeSandbox::new`] with a read denylist that grants are checked against.
    pub fn with_read_denylist(
        info: SandboxInfo,
        read_denylist: ReadDenylist,
    ) -> (Arc<Self>, Arc<Mutex<usize>>) {
        let calls = Arc::new(Mutex::new(0));
        let control = Arc::new(Self {
            reloaded: info.clone(),
            info,
            failure: None,
            calls: Arc::clone(&calls),
            read_denylist: Some(read_denylist),
        });
        (control, calls)
    }
}

#[cfg(any(test, feature = "test-support"))]
#[async_trait::async_trait]
impl SandboxControl for FakeSandbox {
    fn info(&self) -> SandboxInfo {
        self.info.clone()
    }

    async fn reload(&self) -> Result<SandboxInfo, String> {
        *self.calls.lock().expect("calls") += 1;
        match &self.failure {
            Some(message) => Err(message.clone()),
            None => Ok(self.reloaded.clone()),
        }
    }

    fn read_denylist(&self) -> Option<ReadDenylist> {
        self.read_denylist.clone()
    }
}

#[cfg(test)]
mod tests;
