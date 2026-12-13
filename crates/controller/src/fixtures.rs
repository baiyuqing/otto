//! Test support that needs a [`Controller`]: a controller built on temporary
//! directories ([`controller`], [`controller_with_memory_service`]) and
//! [`runtime_session`], which starts the `otto_assembly::startup` composition
//! for a test. The configuration, builder and scripted provider fixtures are in
//! `otto_assembly::fixtures`.
//!
//! Compiled under `cfg(test)` or the `test-support` feature; never part of a
//! shipped build.

pub mod runtime_session;

use std::path::Path;
use std::sync::Arc;

use otto_assembly::fixtures::{builder, initial_runtime, wire_memory_service};

use crate::Controller;

pub async fn controller(workspace_root: &Path, session_root: &Path) -> Controller {
    let builder = builder(workspace_root, session_root);
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("runner");
    let info = builder.runtime_info(&runtime);
    Controller::new(builder, true, session, runner, info)
}

/// A controller whose builder carries an injected memory service.
pub async fn controller_with_memory_service(
    workspace: &Path,
    session_root: &Path,
    service: Arc<dyn otto_core::memory::MemoryService>,
) -> Controller {
    let mut builder = builder(workspace, session_root);
    wire_memory_service(&mut builder, workspace, service);
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("runner");
    let info = builder.runtime_info(&runtime);
    Controller::new(builder, true, session, runner, info)
}
