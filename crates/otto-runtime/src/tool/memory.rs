//! The memory tools.
//!
//! `memory_search` reads; `remember` and `forget` only ever queue a candidate
//! for human review, because the model's origin never carries write authority
//! through [`crate::memory::Service::propose`]. A direct human `/remember`
//! command is a separate trusted entry point and applies immediately; a model
//! must never claim that authority by creating a generic confirmation.
//!
//! Ownership: each tool holds an `Arc` of the shared service, which stays open
//! for the life of the session. Concurrency and cancellation follow the tool
//! contract: `execute` takes `&self`, and a cancelled token yields the `context
//! canceled` text before any store call.

use std::fmt::Write as _;
pub(crate) mod project_learning;
use std::sync::Arc;

use chrono::Utc;
use otto_core::model::ToolDefinition;
use otto_core::tool::{PersistedOverride, ToolResult};
use serde::Deserialize;
use serde_json::json;
use serde_json::value::RawValue;
use tokio_util::sync::CancellationToken;

use super::result::{capped_text_result, decode_strict_json};
use super::{CONTEXT_CANCELED, Tool, definition, error_result, text_result};
use crate::memory::advice::Advisor;
use crate::memory::{
    CandidateAction, ErrorKind, Origin, ProposeRequest, Provenance, RecordRef, Scope,
    SearchRequest, Service,
};

const MEMORY_SEARCH_LIMIT: usize = 20;
const MEMORY_SEARCH_TOKEN_BUDGET: usize = 4000;
type SourceSessionStatus = dyn Fn(&str) -> &'static str + Send + Sync;

/// Reads the records this session is bound to.
pub(crate) struct MemorySearchTool {
    service: Arc<Service>,
    scopes: Vec<Scope>,
    max_output_bytes: usize,
    pub(crate) session: Option<Arc<dyn otto_session::SessionHandle>>,
    pub(crate) source_status: Option<Box<SourceSessionStatus>>,
}

impl MemorySearchTool {
    pub fn new(service: Arc<Service>, scopes: Vec<Scope>, max_output_bytes: usize) -> Self {
        Self {
            service,
            scopes,
            max_output_bytes,
            session: None,
            source_status: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MemorySearchArgs {
    #[serde(default)]
    query: String,
    id: Option<String>,
    #[serde(default)]
    workspace_inventory: bool,
    #[serde(default)]
    cursor: String,
}

/// The schema advertised for `memory_search`.
pub fn memory_search_definition() -> ToolDefinition {
    definition(
        "memory_search",
        "Search remembered facts and preferences for the current user and \
            workspace. Query terms match as case-insensitive substrings of record \
            text, kind, key and labels; an empty query lists recently updated \
            records. A search returns active records only. An id lookup returns the \
            record in any state and shows state, and superseded_by when set. \
            Previous turns retain only record IDs; use id to read the \
             current scope and revision before proposing an update or forget. For a project's \
             inventory and Markdown locations use workspace_inventory and follow next_cursor.",
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Space-separated terms matched as case-insensitive substrings of text, kind, key and labels; empty lists recently updated active records"
                },
                "workspace_inventory": {"type":"boolean","description":"Page this project's records with file locations, independently of recall"},
                "cursor": {"type":"string","description":"Continuation from a workspace inventory page"},
                "id": {
                    "type": "string",
                    "description": "Exact record ID to look up in this session's scopes in any state; the output shows the record state; omit query when using id"
                }
            }
        }),
    )
}

pub(crate) const MEMORY_SEARCH_RETRY: (&str, otto_core::model::RetrySafety) =
    ("memory_search", otto_core::model::RetrySafety::ReadOnly);

#[async_trait::async_trait]
impl Tool for MemorySearchTool {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        MEMORY_SEARCH_RETRY.1
    }

    fn definition(&self) -> ToolDefinition {
        memory_search_definition()
    }

    async fn execute(&self, arguments: &RawValue, cancel: &CancellationToken) -> ToolResult {
        let args: MemorySearchArgs = match decode_strict_json(arguments.get(), &[]) {
            Ok(args) => args,
            Err(message) => return error_result(message),
        };
        if cancel.is_cancelled() {
            return error_result(CONTEXT_CANCELED);
        }
        let mut content = String::new();
        let exact_lookup = args.id.is_some();
        let root = self
            .session
            .as_ref()
            .and_then(|s| {
                s.messages()
                    .into_iter()
                    .rev()
                    .find(|m| m.role == otto_core::model::Role::User)
            })
            .and_then(|m| m.input_provenance)
            .filter(|facts| facts.transport == otto_core::model::InputTransport::Local)
            .and_then(|_| self.service.directory())
            .unwrap_or_else(|| std::path::Path::new("~/.otto/memory"));
        let records = if args.workspace_inventory {
            if args.id.is_some() || !args.query.is_empty() {
                return error_result("use workspace_inventory separately from id or query");
            }
            let Some(scope) = self
                .scopes
                .iter()
                .find(|s| s.namespace == crate::memory::NAMESPACE_WORKSPACE)
            else {
                return error_result("no bound workspace");
            };
            let (now, cursor) = if args.cursor.is_empty() {
                if let Err(error) = self.service.refresh_indexes() {
                    return error_result(error);
                }
                (Utc::now(), String::new())
            } else if let Some((stamp, position)) = args.cursor.split_once('|')
                && let Ok(time) = stamp.parse::<chrono::DateTime<Utc>>()
                && !position.is_empty()
            {
                (time, position.to_owned())
            } else {
                return error_result("invalid workspace inventory cursor");
            };
            let page = match self.service.list(&crate::memory::ListRequest {
                scopes: vec![scope.clone()],
                limit: MEMORY_SEARCH_LIMIT,
                cursor,
                now,
                ..Default::default()
            }) {
                Ok(page) => page,
                Err(error) => return error_result(error),
            };
            let continuation = if page.next_cursor.is_empty() {
                String::new()
            } else {
                format!("{}|{}", now.to_rfc3339(), page.next_cursor)
            };
            if page.records.is_empty() && continuation.is_empty() && args.cursor.is_empty() {
                return text_result("No active records in this workspace.");
            }
            let _ = writeln!(
                content,
                "Store host: {}/workspaces/{}/MEMORY.md\nnext_cursor={}",
                root.display(),
                crate::memory::files::scope_directory(&scope.id),
                continuation
            );
            page.records
                .into_iter()
                .filter(|r| r.effective(now))
                .collect()
        } else if !args.cursor.is_empty() {
            return error_result("cursor requires workspace_inventory");
        } else if let Some(id) = args.id {
            if !args.query.is_empty() {
                return error_result("use either id or query, not both");
            }
            let mut records = Vec::new();
            for scope in &self.scopes {
                match self.service.get(&RecordRef {
                    scope: scope.clone(),
                    id: id.clone(),
                }) {
                    Ok(record) => {
                        records.push(record);
                        break;
                    }
                    Err(error) if error.is(ErrorKind::NotFound) => {}
                    Err(error) => return error_result(error),
                }
            }
            records
        } else {
            match self.service.search(&SearchRequest {
                query: args.query,
                scopes: self.scopes.clone(),
                limit: MEMORY_SEARCH_LIMIT,
                token_budget: MEMORY_SEARCH_TOKEN_BUDGET,
                now: Utc::now(),
                ..SearchRequest::default()
            }) {
                Ok(result) => result.records,
                Err(error) => return error_result(error),
            }
        };
        if records.is_empty() && content.is_empty() {
            return ToolResult {
                content: "no matching records".into(),
                persisted: Some(PersistedOverride::turn("0 records")),
                is_error: false,
                outcome_override: None,
            };
        }

        let mut ids = Vec::with_capacity(records.len());
        for record in &records {
            let _ = writeln!(
                content,
                "Store host: {}/records/{}.md",
                root.display(),
                record.id
            );
            if !record.source.session_id.is_empty() {
                let _ = writeln!(
                    content,
                    "Source: session={} messages={}",
                    record.source.session_id,
                    record.source.message_ids.join(",")
                );
                if exact_lookup && let Some(status) = &self.source_status {
                    let _ = writeln!(
                        content,
                        "Source session status: {}",
                        status(&record.source.session_id)
                    );
                }
            }
            if exact_lookup && let Some(session) = &self.session {
                let turns: Vec<String> = session
                    .memory_references()
                    .into_iter()
                    .filter(|turn| turn.records.iter().any(|r| r.id == record.id))
                    .map(|turn| turn.user_message_id)
                    .collect();
                let _ = writeln!(
                    content,
                    "Recorded recall in this session (user message IDs): {:?}",
                    turns
                );
            }
            if args.workspace_inventory {
                let _ = writeln!(
                    content,
                    "Topic: {}",
                    record.labels.first().unwrap_or(&record.kind)
                );
            }
            let _ = writeln!(
                content,
                "applicability={} evidence={}",
                record
                    .metadata
                    .get(crate::memory::evidence::APPLICABILITY)
                    .map_or("", String::as_str),
                serde_json::to_string(
                    &crate::memory::evidence::read(&record.metadata).unwrap_or_default()
                )
                .unwrap_or_default()
            );
            ids.push(record.id.as_str());
            let superseded_by = if record.superseded_by.is_empty() {
                String::new()
            } else {
                format!(" superseded_by={}", record.superseded_by)
            };
            let _ = writeln!(
                content,
                "id={} scope={}/{} kind={} key={} revision={} state={}{} text={}",
                record.id,
                record.scope.namespace,
                record.scope.id,
                record.kind,
                record.key,
                record.revision,
                record.state().as_str(),
                superseded_by,
                record.text
            );
        }
        let mut rendered = capped_text_result(&content, self.max_output_bytes);
        rendered.persisted = Some(PersistedOverride::turn(format!(
            "{} records: {}",
            records.len(),
            ids.join(", ")
        )));
        rendered
    }
}

/// Proposes a record for human review.
pub(crate) struct RememberTool {
    pub(crate) project_learning: Option<project_learning::ProjectLearning>,
    service: Arc<Service>,
    user_scope: Scope,
    workspace_scope: Scope,
    advisor: Option<Arc<Advisor>>,
    session_id: String,
    turn_origin: Option<Arc<otto_session::origin::TurnOrigin>>,
}

impl RememberTool {
    pub fn new(service: Arc<Service>, user_scope: Scope, workspace_scope: Scope) -> Self {
        Self {
            service,
            user_scope,
            workspace_scope,
            advisor: None,
            project_learning: None,
            session_id: String::new(),
            turn_origin: None,
        }
    }

    pub(crate) fn with_turn_context(
        mut self,
        session_id: impl Into<String>,
        origin: Arc<otto_session::origin::TurnOrigin>,
    ) -> Self {
        self.session_id = session_id.into();
        self.turn_origin = Some(origin);
        self
    }

    /// Adds advisory review hints to the candidates this tool queues.
    pub(crate) fn with_advisor(mut self, advisor: Option<Arc<Advisor>>) -> Self {
        self.advisor = advisor;
        self
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RememberArgs {
    #[serde(default)]
    project_correction: bool,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    confidence: f64,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    target_id: String,
    #[serde(default)]
    base_revision: u64,
    /// Omission preserves bindings; an explicit empty list requests removal.
    #[serde(default)]
    evidence: Option<Vec<crate::memory::evidence::Evidence>>,
    #[serde(default)]
    applicability: String,
    #[serde(default)]
    condition_changed: bool,
}

/// The schema advertised for `remember`.
pub fn remember_definition() -> ToolDefinition {
    definition(
        "remember",
        "Propose a fact or preference to remember. Returns a version-bound \
            candidate and its state. Otto's approval authority reviews its content \
            and scope before applying it; AUTO uses original user evidence and \
            MANUAL requires a person. Pending is not a completed memory change. \
            Evidence pins exact same-scope revisions or reported immutable observation events \
            (not monitored); omit to preserve bindings on update, or pass [] to remove. \
            Applicability changes require review and explicit rebinding.",
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "project_correction": {"type":"boolean","description":"Capture an explicit lasting project convention; text must quote the current user message exactly; supply a stable key"},
                "kind": {"type": "string", "description": "Record category, e.g. preference, instruction, fact"},
                "key": {"type": "string", "description": "Stable key for updating this record later"},
                "text": {"type": "string", "description": "Text to remember"},
                "scope": {"type": "string", "enum": ["user", "workspace"], "description": "user applies in every workspace and is for how the user wants the agent \
                    to work (working habits, communication preferences); workspace \
                    (default) is for this project only. For an update, use the scope of the \
                    target record as returned by memory_search. A user-scope preference or \
                    instruction needs a key"},
                "labels": {"type": "array", "items": {"type": "string"}},
                "confidence": {"type": "number", "description": "Confidence from 0 to 1"},
                "reason": {"type": "string", "description": "Why this should be remembered"},
                "target_id": {"type": "string", "description": "Existing record ID, from memory_search, when proposing an update"},
                "base_revision": {"type": "integer", "description": "Revision of the record being updated, from memory_search"},
                "evidence": crate::memory::evidence::schema(),
                "applicability": {"type": "string", "maxLength": 512, "description": "Conditions supporting this conclusion; required with nonempty evidence; metadata byte limits apply"},
                "condition_changed": {"type": "boolean", "description": "Explicit report that applicability changed; requires target_id and base_revision; marks it and dependents needs_review"}
            },
            "required": ["kind", "text"]
        }),
    )
}

pub(crate) const REMEMBER_RETRY: (&str, otto_core::model::RetrySafety) =
    ("remember", otto_core::model::RetrySafety::NonIdempotent);

#[async_trait::async_trait]
impl Tool for RememberTool {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        REMEMBER_RETRY.1
    }

    fn definition(&self) -> ToolDefinition {
        remember_definition()
    }

    async fn execute(&self, arguments: &RawValue, cancel: &CancellationToken) -> ToolResult {
        let args: RememberArgs = match decode_strict_json(arguments.get(), &["kind", "text"]) {
            Ok(args) => args,
            Err(message) => return error_result(message),
        };
        if cancel.is_cancelled() {
            return error_result(CONTEXT_CANCELED);
        }
        let scope = match args.scope.as_str() {
            "" | "workspace" => self.workspace_scope.clone(),
            "user" => self.user_scope.clone(),
            other => {
                return error_result(format!(
                    "invalid scope {other:?}: use \"user\" or \"workspace\""
                ));
            }
        };
        let action = if args.condition_changed {
            CandidateAction::NeedsReview
        } else if args.target_id.is_empty() {
            CandidateAction::Create
        } else {
            CandidateAction::Update
        };
        let mut metadata = std::collections::BTreeMap::new();
        if let Some(origin) = self.turn_origin.as_ref().and_then(|origin| origin.get()) {
            metadata.insert(
                crate::memory::PRESENTATION_ORIGIN_METADATA.into(),
                origin.as_str().to_owned(),
            );
        }
        if args.condition_changed && (args.target_id.is_empty() || args.base_revision == 0) {
            return error_result("condition_changed requires target_id and base_revision");
        }
        if !args.target_id.is_empty() && !args.condition_changed && args.evidence.is_none() {
            let current = match self.service.get(&RecordRef {
                scope: scope.clone(),
                id: args.target_id.clone(),
            }) {
                Ok(current) => current,
                Err(error) => return error_result(error),
            };
            if current.rebind_required() {
                return error_result(
                    "evidence needs explicit verification and rebinding; supply evidence and applicability",
                );
            }
            for (key, value) in current.metadata {
                if key.starts_with("evidence.") {
                    metadata.insert(key, value);
                }
            }
        }
        if args.evidence.is_some() || args.condition_changed || !args.applicability.is_empty() {
            if args.evidence.is_none() && !args.condition_changed {
                return error_result(
                    "applicability changes require explicit evidence bindings (use [] to remove them)",
                );
            }
            if let Err(error) = crate::memory::evidence::bind(
                &mut metadata,
                args.evidence.as_deref().unwrap_or_default(),
                &args.applicability,
                args.condition_changed,
            ) {
                return error_result(error);
            }
        }
        let mut request = ProposeRequest {
            action,
            scope,
            kind: args.kind,
            key: args.key,
            text: args.text,
            labels: args.labels,
            metadata,
            confidence: args.confidence,
            target_id: args.target_id,
            base_revision: args.base_revision,
            reason: args.reason,
            source: Provenance {
                origin: Some(Origin::Model),
                session_id: self.session_id.clone(),
                ..Provenance::default()
            },
            ..ProposeRequest::default()
        };
        if args.project_correction {
            let Some(learning) = &self.project_learning else {
                return error_result("automatic project learning is unavailable");
            };
            if request.scope != self.workspace_scope
                || args.condition_changed
                || args.evidence.is_some()
            {
                return error_result(
                    "automatic project learning requires a plain workspace correction",
                );
            }
            let local = self.turn_origin.as_ref().and_then(|origin| origin.get())
                == Some(otto_session::origin::Origin::terminal());
            return learning
                .capture(&self.service, &self.user_scope, request, cancel, local)
                .await;
        }
        if args.condition_changed {
            // Lifecycle candidates carry only routing/provenance and a reason.
            // Review applies NeedsReview to the existing target and retains its anchors.
            if request.reason.is_empty() {
                request.reason = request.text.clone();
            }
            request.kind.clear();
            request.key.clear();
            request.text.clear();
            request.labels.clear();
            request.confidence = 0.0;
            request
                .metadata
                .retain(|key, _| key == crate::memory::PRESENTATION_ORIGIN_METADATA);
        }
        let Some(advisor) = &self.advisor else {
            return proposal_result(self.service.propose(&request));
        };
        match advisor
            .propose(&self.service, &self.user_scope, vec![request], cancel)
            .await
            .and_then(|mut results| results.pop())
        {
            Some(result) => proposal_result(result),
            None => error_result(CONTEXT_CANCELED),
        }
    }
}

/// Proposes forgetting a record for human review.
pub(crate) struct ForgetTool {
    pub(crate) project_learning: Option<project_learning::ProjectLearning>,
    service: Arc<Service>,
    scopes: Vec<Scope>,
    session_id: String,
    turn_origin: Option<Arc<otto_session::origin::TurnOrigin>>,
}

impl ForgetTool {
    pub fn new(service: Arc<Service>, scopes: Vec<Scope>) -> Self {
        Self {
            project_learning: None,
            service,
            scopes,
            session_id: String::new(),
            turn_origin: None,
        }
    }

    pub(crate) fn with_turn_context(
        mut self,
        session_id: impl Into<String>,
        origin: Arc<otto_session::origin::TurnOrigin>,
    ) -> Self {
        self.session_id = session_id.into();
        self.turn_origin = Some(origin);
        self
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ForgetArgs {
    #[serde(default)]
    scope_namespace: String,
    #[serde(default)]
    scope_id: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    reason: String,
}

/// The schema advertised for `forget`.
pub fn forget_definition() -> ToolDefinition {
    definition(
        "forget",
        "Propose forgetting a remembered record found via memory_search. Returns \
            a version-bound candidate and its state; Otto's approval authority \
            reviews scope before applying it. If only the record ID is available, \
            first call memory_search with id to read its current scope and \
            revision. Pending is not a completed deletion.",
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "scope_namespace": {"type": "string", "description": "Scope namespace of the record, from memory_search"},
                "scope_id": {"type": "string", "description": "Scope ID of the record, from memory_search"},
                "id": {"type": "string", "description": "Record ID to forget"},
                "revision": {"type": "integer", "description": "Record revision, from memory_search"},
                "reason": {"type": "string", "description": "Why this should be forgotten"}
            },
            "required": ["scope_namespace", "scope_id", "id", "revision"]
        }),
    )
}

pub(crate) const FORGET_RETRY: (&str, otto_core::model::RetrySafety) =
    ("forget", otto_core::model::RetrySafety::NonIdempotent);

#[async_trait::async_trait]
impl Tool for ForgetTool {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        FORGET_RETRY.1
    }

    fn definition(&self) -> ToolDefinition {
        forget_definition()
    }

    async fn execute(&self, arguments: &RawValue, cancel: &CancellationToken) -> ToolResult {
        let args: ForgetArgs = match decode_strict_json(
            arguments.get(),
            &["scope_namespace", "scope_id", "id", "revision"],
        ) {
            Ok(args) => args,
            Err(message) => return error_result(message),
        };
        if cancel.is_cancelled() {
            return error_result(CONTEXT_CANCELED);
        }
        let scope = Scope::new(args.scope_namespace, args.scope_id);
        if !self.scopes.contains(&scope) {
            return error_result("scope is not one of the scopes this session is bound to");
        }
        let mut metadata = std::collections::BTreeMap::new();
        if let Some(origin) = self.turn_origin.as_ref().and_then(|origin| origin.get()) {
            metadata.insert(
                crate::memory::PRESENTATION_ORIGIN_METADATA.into(),
                origin.as_str().to_owned(),
            );
        }
        let mut proposal = ProposeRequest {
            action: CandidateAction::Forget,
            scope,
            metadata,
            target_id: args.id,
            base_revision: args.revision,
            reason: args.reason,
            source: Provenance {
                origin: Some(Origin::Model),
                session_id: self.session_id.clone(),
                ..Provenance::default()
            },
            ..ProposeRequest::default()
        };
        if proposal.scope.namespace == crate::memory::NAMESPACE_WORKSPACE
            && let Some(learning) = &self.project_learning
            && let Ok((source, _)) =
                project_learning::source(&learning.input, learning.session.as_ref(), "")
        {
            let reference = RecordRef {
                scope: proposal.scope.clone(),
                id: proposal.target_id.clone(),
            };
            let current = match self.service.get(&reference) {
                Ok(record) => record,
                Err(error) => return error_result(error),
            };
            if current.revision != proposal.base_revision {
                return error_result("record revision has changed");
            }
            if current
                .metadata
                .get(crate::memory::PROJECT_CORRECTION)
                .is_some_and(|v| v == "1")
            {
                proposal.source = source;
                let candidate = match self.service.propose_project_correction(&proposal) {
                    Ok(candidate) => candidate,
                    Err(error) => return error_result(error),
                };
                if let Err(error) = crate::memory::approval::await_project_review(
                    &learning.approvals,
                    &learning.workspace,
                    &self.scopes,
                    &candidate,
                    cancel,
                )
                .await
                {
                    return error_result(error);
                }
                if self.service.get_tombstone(&reference).is_ok() {
                    return text_result(format!(
                        "Forgot project memory {}. The original conversation is unchanged.",
                        reference.id
                    ));
                }
                return text_result(format!(
                    "No confirmed deletion. Review candidate {}.",
                    candidate.id
                ));
            }
        }
        proposal_result(self.service.propose(&proposal))
    }
}

/// The shared reply of `remember` and `forget`.
/// Tells the model how the person decides a queued candidate, so it can point
/// them there instead of claiming nobody can. It grants the model nothing:
/// every path named here is a human command.
const REVIEW_HINT: &str = "You cannot approve it yourself. Otto's approval authority reviews this \
    exact candidate against original user evidence and live policy. If a \
    human decision is needed, use /memory in chat or /memory review in the \
    terminal. Report its actual state; queued does not mean applied.";

fn proposal_result(outcome: crate::memory::Result<Vec<crate::memory::Candidate>>) -> ToolResult {
    let candidates = match outcome {
        Ok(candidates) => candidates,
        Err(error) => return error_result(error),
    };
    match candidates.first() {
        None => text_result("proposal was not queued for review"),
        Some(candidate) => text_result(format!(
            "candidate {} queued for approval review (state={}). {REVIEW_HINT}",
            candidate.id,
            candidate.state.as_str()
        )),
    }
}

#[cfg(test)]
mod tests;
