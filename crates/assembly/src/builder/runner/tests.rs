//! Tests of a scripted [`Runner`]: turns, follow-ups, compaction, one-shot
//! text, the approval dialogue, the accessors, the lost-guidance notice, the
//! turn budget and image turns, and the deadline of a workflow tool call on a
//! built runner. The doubles shared by those tests are here.

use super::*;
use otto_core::diagnostics::{Diagnostics, Kind, Observer};
use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};
use otto_subagent::tasks::Tasks;

mod accessors_tests;
mod budget_tests;
mod dialogue_tests;
mod execute_tool_tests;
mod images_tests;
mod notice_tests;
mod turns_tests;

/// One `Diagnostics::start` call: the operation kind, its id, the provider
/// name and the model.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Started {
    kind: String,
    operation_id: String,
    provider: String,
    model: String,
}

/// Records the content-free observations a runner reports.
#[derive(Default)]
struct RecordingDiagnostics {
    started: Mutex<Vec<Started>>,
    wake_skips: Mutex<Vec<(String, usize)>>,
}

impl RecordingDiagnostics {
    fn started(&self) -> Vec<Started> {
        self.started.lock().unwrap().clone()
    }

    fn wake_skips(&self) -> Vec<(String, usize)> {
        self.wake_skips.lock().unwrap().clone()
    }
}

impl Diagnostics for RecordingDiagnostics {
    fn start(
        &self,
        kind: Kind,
        operation_id: &str,
        _tool: Option<&str>,
        provider: &str,
        model: &str,
    ) -> Arc<dyn Observer> {
        self.started.lock().unwrap().push(Started {
            kind: format!("{kind:?}"),
            operation_id: operation_id.to_owned(),
            provider: provider.to_owned(),
            model: model.to_owned(),
        });
        Arc::new(otto_core::diagnostics::Noop)
    }

    fn turn_budget_wake_skipped(&self, budget_id: &str, pending_notifications: usize) {
        self.wake_skips
            .lock()
            .unwrap()
            .push((budget_id.to_owned(), pending_notifications));
    }
}

/// Whether `id` has the form of [`new_operation_id`]: `op_` and 32 lowercase
/// hex characters. The default generator of `Options` yields `op_1`, `op_2`.
fn is_fresh_operation_id(id: &str) -> bool {
    id.strip_prefix("op_").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// A provider that answers every request with `text`.
fn answering(text: &str) -> Arc<FakeProvider> {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text(text, Usage::default())]);
    provider
}

/// A scripted runner over an in-memory session with no id.
fn scripted(provider: &Arc<FakeProvider>) -> Runner {
    Runner::scripted(
        SharedSession::memory(Header::default()),
        Arc::clone(provider) as Arc<dyn Provider + Send + Sync>,
        Arc::new(Tasks::new()),
    )
}

/// The text of every message of `role` in the session of `runner`.
fn texts(runner: &Runner, role: otto_core::model::Role) -> Vec<String> {
    runner
        .session()
        .messages()
        .iter()
        .filter(|message| message.role == role)
        .map(Message::text)
        .collect()
}
