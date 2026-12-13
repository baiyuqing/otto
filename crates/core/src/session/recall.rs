//! Local session evidence, separate from long-term memory and provider compaction.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

use super::PiMessage;

pub const TOOL_NAME: &str = "session_recall";
pub const MAX_CLAIMS: usize = 12;
pub const MAX_CLAIM_BYTES: usize = 512;
pub const MAX_CLAIM_REFS: usize = 4;

/// An opaque locator, not an authorization token. Scope is checked on every use.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceRef(String);

impl std::fmt::Debug for SourceRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SourceRef(..)")
    }
}

impl SourceRef {
    pub fn for_entry(session: &str, entry: &str) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"otto/session-source/v1\0");
        hash.update((session.len() as u64).to_be_bytes());
        hash.update(session.as_bytes());
        hash.update(entry.as_bytes());
        use std::fmt::Write as _;
        let mut locator = String::from("s1:");
        for byte in hash.finalize() {
            let _ = write!(locator, "{byte:02x}");
        }
        Self(locator)
    }

    pub fn is_valid(&self) -> bool {
        self.0.len() == 67
            && self.0.starts_with("s1:")
            && self.0.as_bytes()[3..]
                .iter()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryRole {
    User,
    Assistant,
    Tool,
}

/// One policy for recall and checkpoint source membership. The journal's tool
/// name does not attest to current caller visibility, so v1 admits no tool results.
pub fn source_role(message: &PiMessage) -> Option<HistoryRole> {
    match message.role.as_str() {
        "user" => Some(HistoryRole::User),
        "assistant" => Some(HistoryRole::Assistant),
        _ => None,
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Completeness {
    Complete,
    Preview,
    Truncated,
}

#[derive(Serialize)]
pub struct HistoryItem {
    #[serde(rename = "ref")]
    pub source: SourceRef,
    pub turn: Option<SourceRef>,
    pub role: HistoryRole,
    pub text: String,
    pub completeness: Completeness,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimKind {
    UserStatement,
    ToolObservation,
    Inference,
}

/// Model-asserted evidence, not a program-generated coverage edge or proof.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub text: String,
    pub scope: String,
    pub kind: ClaimKind,
    pub refs: Vec<SourceRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supersedes: Vec<SourceRef>,
}

impl Claim {
    pub fn valid_shape(&self) -> bool {
        !self.text.trim().is_empty()
            && self.text.len() <= MAX_CLAIM_BYTES
            && !self.scope.trim().is_empty()
            && self.scope.len() <= 96
            && !self
                .text
                .chars()
                .chain(self.scope.chars())
                .any(char::is_control)
            && !self.refs.is_empty()
            && self.refs.len() <= MAX_CLAIM_REFS
            && self.supersedes.len() <= MAX_CLAIM_REFS
            && self
                .refs
                .iter()
                .chain(&self.supersedes)
                .all(SourceRef::is_valid)
    }
}

/// The redaction a session store applies to local recall text. The
/// implementation lives outside `otto-core` (`otto_redact::redactor::Redactor`),
/// so the `Session` port depends on this trait and not on a concrete redactor.
pub trait RecallRedaction {
    /// Whether exact boundary redaction has a safe replacement. When this is
    /// false the redaction fails closed.
    fn allows_dynamic_content(&self) -> bool;

    /// Sanitizes native record text for a local-only recall projection.
    /// Returns `None` when the text cannot be made safe.
    fn redact_local_recall(&self, text: &str) -> Option<String>;
}

/// The session supplies a branch revision and validates source availability.
/// Revision is process-local input to compare-and-append, not persisted.
pub struct CitationSources {
    pub revision: String,
    pub fresh: BTreeMap<String, SourceRef>,
    pub inherited: BTreeSet<SourceRef>,
}
