//! Base retry safety of the built-in tools.
//!
//! The declaration belongs to the tool implementation, never to model-supplied
//! arguments or configuration. Each attempt records it, and only
//! [`RetrySafety::ReadOnly`] has a consumer today: after process loss or a
//! session takeover, a call left without a result is run again by the agent
//! when its tool is `ReadOnly` now and was when the attempt started.
//! Idempotent writes are not automatically replayed either. Tool implementations
//! own the metadata aggregated here for recovery before runtime construction.
//! This module is in `otto-controller` because the table includes the
//! `approval_queue` tool of [`crate::otto_tool`]. `otto-cli` and the session
//! replacement of the controller pass [`is_replayable`] to the session lease.

use otto_core::model::RetrySafety;

/// Recovery directory assembled from tool-owned metadata; no safety policy lives here.
const BASE_SAFETY: &[(&str, RetrySafety)] = &[
    otto_file_tools::read::READ_RETRY,
    otto_file_tools::write::WRITE_RETRY,
    otto_file_tools::edit::EDIT_RETRY,
    otto_shell_tool::bash::BASH_RETRY,
    otto_skill::tool::SKILL_RETRY,
    otto_memory::tool::MEMORY_SEARCH_RETRY,
    otto_memory::tool::REMEMBER_RETRY,
    otto_memory::tool::FORGET_RETRY,
    crate::otto_tool::APPROVAL_QUEUE_RETRY,
    otto_tool::approval::REQUEST_APPROVAL_RETRY,
    otto_model_tools::LIST_MODELS_RETRY,
    otto_session_tools::plan::UPDATE_PLAN_RETRY,
    otto_session_tools::goal::MANAGE_GOAL_RETRY,
    otto_schedule::remind::REMIND_RETRY,
    otto_schedule::remind::REMIND_STATUS_RETRY,
    otto_schedule::remind::REMIND_CANCEL_RETRY,
    otto_web_tools::WEB_FETCH_RETRY,
    otto_web_tools::WEB_SEARCH_RETRY,
    otto_assembly::task_control::tools::TASK_QUEUE_RETRY,
    otto_assembly::task_control::tools::TASK_REPLY_RETRY,
    otto_assembly::task_control::tools::TASK_STEER_RETRY,
    otto_schedule::tools::SCHEDULE_RETRY,
    otto_schedule::tools::SCHEDULE_LIST_RETRY,
    otto_schedule::tools::SCHEDULE_CANCEL_RETRY,
    otto_workflow::tools::SUBMIT_RETRY,
    otto_workflow::tools::LIST_RETRY,
    otto_workflow::tools::GET_RETRY,
    otto_workflow::tools::DECIDE_RETRY,
    otto_workflow::tools::STOP_RETRY,
    otto_subagent::tools::AGENT_YIELD_RETRY,
    otto_subagent::tools::AGENT_RETRY,
    otto_subagent::tools::AGENT_STATUS_RETRY,
    otto_subagent::tools::AGENT_SEND_RETRY,
    otto_subagent::tools::AGENT_CANCEL_RETRY,
    otto_subagent::runner::AGENT_REPORT_RETRY,
    otto_delivery::START_DELIVERY_TASK_RETRY,
    otto_mcp::tool::MCP_SEARCH_TOOLS_RETRY,
    otto_mcp::tool::MCP_CALL_TOOL_RETRY,
    otto_tool::approval::APPROVAL_PENDING_RETRY,
    otto_tool::approval::APPROVAL_REVOKE_RETRY,
];

/// The declared base safety of the built-in tool `name`, or `None` when the
/// name is not a built-in.
pub(crate) fn declared_safety(name: &str) -> Option<RetrySafety> {
    BASE_SAFETY
        .iter()
        .find(|(tool, _)| *tool == name)
        .map(|(_, safety)| *safety)
}

/// Whether a call to `name` may be run again after process loss or a
/// takeover: the tool is a built-in declared `ReadOnly`.
pub fn is_replayable(name: &str) -> bool {
    declared_safety(name) == Some(RetrySafety::ReadOnly)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The golden tool schemas name every built-in tool the provider sees.
    const RECORDED_DEFINITIONS: &str = include_str!("../tests/testdata/tool_definitions.jsonl");

    #[test]
    fn every_native_tool_implementation_explicitly_declares_safety() {
        fn check(dir: &std::path::Path, count: &mut usize) {
            for entry in std::fs::read_dir(dir).expect("source directory") {
                let path = entry.expect("source entry").path();
                let name = path.file_name().unwrap().to_string_lossy();
                // Out-of-line test modules: `tests`, `tests.rs`, `*_tests`, `*_tests.rs`;
                // `fixtures` and `doubles` are test support compiled under `cfg(test)` or
                // `test-support`.
                let stem = name.trim_end_matches(".rs");
                if stem == "tests"
                    || stem.ends_with("_tests")
                    || stem == "fixtures"
                    || stem == "doubles"
                {
                    continue;
                }
                if path.is_dir() {
                    check(&path, count);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let source = std::fs::read_to_string(&path).expect("Rust source");
                    // Test doubles intentionally exercise the conservative default.
                    let production = source.split("\n#[cfg(test)]\nmod tests").next().unwrap();
                    for marker in ["impl Tool for ", "impl otto_tool::Tool for "] {
                        for implementation in production.split(marker).skip(1) {
                            let body = implementation.split("\nimpl ").next().unwrap();
                            assert!(
                                body.contains("fn retry_safety("),
                                "{}: {} has no explicit retry safety",
                                path.display(),
                                implementation.lines().next().unwrap()
                            );
                            *count += 1;
                        }
                    }
                }
            }
        }
        let mut count = 0;
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for dir in [
            manifest.join("src"),
            manifest.join("../assembly/src"),
            manifest.join("../tool/src"),
            manifest.join("../file-tools/src"),
            manifest.join("../shell-tool/src"),
            manifest.join("../web-tools/src"),
            manifest.join("../session-tools/src"),
            manifest.join("../model-tools/src"),
            manifest.join("../mcp/src"),
            manifest.join("../skill/src"),
            manifest.join("../memory/src"),
            manifest.join("../plugin/src"),
            manifest.join("../delivery/src"),
            manifest.join("../schedule/src"),
            manifest.join("../subagent/src"),
        ] {
            check(&dir, &mut count);
        }
        assert!(
            count >= 35,
            "tool implementation scan must not be empty: {count}"
        );
    }

    #[test]
    fn recovery_metadata_has_unique_names() {
        let mut names = std::collections::HashSet::new();
        for (name, _) in BASE_SAFETY {
            assert!(names.insert(name), "duplicate owner metadata for {name}");
        }
    }

    #[test]
    fn every_builtin_tool_is_classified() {
        for line in RECORDED_DEFINITIONS
            .lines()
            .filter(|line| !line.trim().is_empty())
        {
            let value: serde_json::Value = serde_json::from_str(line).expect("golden line");
            let name = value["name"].as_str().expect("golden name");
            assert!(
                declared_safety(name).is_some(),
                "built-in tool {name:?} has no declared retry safety; declare owner metadata in its implementation and aggregate it in \
                 crates/controller/src/retry_safety.rs (NonIdempotent unless it is read-only)"
            );
        }
    }

    #[test]
    fn only_read_only_tools_are_replayable() {
        for name in [
            "read",
            "memory_search",
            "agent_status",
            "remind_status",
            "list_models",
        ] {
            assert!(is_replayable(name), "{name}");
        }
        for name in [
            "ls",
            "find",
            "grep",
            "write",
            "edit",
            "bash",
            "skill",
            "remember",
            "agent_yield",
            "approval_revoke",
            "approval_queue",
            "update_plan",
            "mcp__x__y",
            "",
        ] {
            assert!(!is_replayable(name), "{name}");
        }
    }
}
