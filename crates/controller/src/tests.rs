mod session_delete;

use super::*;
use crate::fixtures::controller;
use otto_assembly::fixtures::{builder, initial_runtime, seatbelt_info, user};
use otto_config_store::sandbox_edit::SandboxChange;
use otto_sandbox::control::FakeSandbox;
use otto_sandbox::info::SandboxNetwork;
use otto_subagent::doubles::child_store;

/// The `heartbeat` file layout `session::lease` writes, reproduced here
/// to simulate a running holder without a live `Lease` of this process's
/// own (see [`otto_session::tests`]'s test-safety note for the same
/// pattern).
fn lease_heartbeat_bytes(epoch: u64, host: &str, pid: u32, released: bool, seq: u64) -> Vec<u8> {
    let json = serde_json::json!({
        "epoch": epoch,
        "host": host,
        "pid": pid,
        "released": released,
        "seq": seq,
    })
    .to_string();
    let mut bytes = vec![b' '; 512];
    bytes[..json.len()].copy_from_slice(json.as_bytes());
    bytes[511] = b'\n';
    bytes
}

/// Reads a lease's fixed-size heartbeat file and reports whether its
/// `released` field is `true`. Parses only that one field, matching
/// [`otto_session::lease`]'s own doc comment on why the heartbeat is
/// read back in tests elsewhere in this crate.
fn heartbeat_released(session_path: &str) -> bool {
    let heartbeat = Path::new(session_path)
        .with_extension("lease")
        .join("heartbeat");
    let bytes = std::fs::read(&heartbeat).expect("read heartbeat");
    let text = String::from_utf8_lossy(&bytes);
    text.contains("\"released\":true")
}

mod admission;
mod approval_dialogue;
mod approvals;
mod context_report;
mod delayed_prompt;
mod herdr_metadata;
mod inspection;
mod lib_items;
mod lifecycle;
mod migrate;
mod model_selection;
mod permissions_command;
mod queued_inputs;
mod resume_and_archive;
mod runtime_control;
mod sandbox_amendment;
mod sandbox_approval;
mod scheduled;
mod session_creation;
mod session_owned_resources;
mod session_replacement;
mod tasks_and_wake;
mod trace;
