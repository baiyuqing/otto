//! The startup composition of `otto-assembly`: environment
//! capture, layered configuration, the redaction boundary, storage, the
//! workspace, the sandbox and the memory service.
//!
//! `otto_cli::run` calls the phase functions in order, for every frontend, and
//! keeps its own steps between them (flag-specific checks, session resume,
//! frontend selection). `otto_controller::fixtures::runtime_session` runs the same phases
//! straight through for tests. Every warning goes to the `stderr` writer at
//! the moment its step emits it, and every error string is already redacted by
//! the boundary.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use otto_config::resolve::{Overrides, Runtime};
use otto_config::{
    File, MemoryRuntime, SandboxSettings, resolve_mcp, resolve_memory, resolve_sandbox,
};
use tokio_util::sync::CancellationToken;

use otto_auth::{CapturedAuth, capture_auth_credentials};
use otto_sandbox::direct::DirectDriver;
use otto_sandbox::environment::{EnvironmentOptions, EnvironmentSnapshot, resolve_environment};
use otto_sandbox::{Executor, FilesystemMode, NetworkMode, Policy};

use otto_workspace::confined::Workspace;

use super::boundary::{self, BoundaryInputs};
use super::builder::{Builder, Shared, resolve_initial_runtime};
use super::sandbox_runtime::{
    OpenOptions, normalize_sandbox_runtime, open_sandbox_runtime, sandbox_runtime_warning,
    settings_from_config,
};
use super::sandbox_switch::{SandboxReloader, SandboxSwitch};
use otto_fs::{canonical_directory, canonical_executable_file};

/// Darwin's process argument/environment budget is about 1 MiB. These
/// ceilings are deliberately larger while still bounding injected snapshots.
const MAX_LOOKUP_ENVIRONMENT_NAME_BYTES: usize = 4 << 10;
const MAX_LOOKUP_ENVIRONMENT_ENTRY_BYTES: usize = 1 << 20;
const MAX_LOOKUP_ENVIRONMENT_ENTRIES: usize = 1 << 18;
const MAX_LOOKUP_ENVIRONMENT_BYTES: usize = 8 << 20;
pub const MAX_CAPTURED_ENVIRONMENT_ENTRIES: usize = 1 << 19;
pub const MAX_CAPTURED_ENVIRONMENT_BYTES: usize = 16 << 20;

const ENVIRONMENT_SNAPSHOT_TOO_LARGE: &str = "process environment snapshot is too large";

/// The process environment, parsed into names and values.
pub type EnvironmentLookup = HashMap<String, String>;

/// The boundary that exists before a profile is resolved.
pub struct StartupBoundary {
    pub sandbox_secrets: Vec<String>,
    pub complete: bool,
    pub config: File,
    pub environment: HashMap<String, String>,
    pub base_url: String,
}

impl StartupBoundary {
    fn inputs(&self) -> BoundaryInputs<'_> {
        BoundaryInputs {
            sandbox_secrets: &self.sandbox_secrets,
            sandbox_secrets_complete: self.complete,
            config: &self.config,
            environment: &self.environment,
            overrides_base_url: &self.base_url,
        }
    }

    pub fn redactor(&self) -> otto_redact::redactor::Redactor {
        boundary::secret_redactor(&self.inputs(), None)
    }

    pub fn allows_dynamic(&self) -> bool {
        self.redactor().allows_dynamic_content()
    }

    pub fn redact(&self, message: &str) -> String {
        redact_with(&self.redactor(), message)
    }
}

/// A closed boundary renders nothing at all, deliberately: an incomplete
/// redaction set must not let a diagnostic escape.
pub fn redact_with(redactor: &otto_redact::redactor::Redactor, message: &str) -> String {
    if !redactor.allows_dynamic_content() {
        return String::new();
    }
    redactor.redact_string(message)
}

fn merge_redactions(first: &[String], second: &[String]) -> (Vec<String>, bool) {
    let mut collector = otto_redact::safetext::SecretCollector::new();
    for group in [first, second] {
        for value in group {
            if !collector.add_form(value) {
                return (collector.values(), false);
            }
        }
    }
    (collector.values(), true)
}

mod compose;
mod environment;
mod sandbox;
mod workspace;

pub use compose::*;
pub use environment::*;
pub use sandbox::*;
pub use workspace::*;

#[cfg(test)]
mod redaction_tests;
