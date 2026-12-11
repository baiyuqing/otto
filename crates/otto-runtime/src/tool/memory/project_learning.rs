//! A project correction refers to the admitted user input, not to model-supplied provenance.
use otto_core::model::Role;
use otto_session::SessionHandle;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::approval::reviewer::{CONTEXT_CUSTOM_TYPE, ReviewContext};
use crate::memory::{
    CandidateRef, CandidateState, Origin, ProposeRequest, Provenance, RecordRef, Scope, Service,
};
use crate::tool::{error_result, text_result};
use otto_core::tool::{PersistedOverride, ToolResult};

/// Only held for the execution of an admitted human input, never its generated follow-ups.
/// The offset binds the next appended user message even when different turns have identical text.
#[derive(Default)]
pub(crate) struct ProjectInput(std::sync::Mutex<Option<usize>>);

pub(crate) struct InputGuard<'a>(&'a ProjectInput);

impl ProjectInput {
    pub(crate) fn begin(&self, session: &dyn SessionHandle) -> InputGuard<'_> {
        *self.0.lock().expect("project input") = Some(session.messages().len());
        InputGuard(self)
    }
}

impl Drop for InputGuard<'_> {
    fn drop(&mut self) {
        *self.0.0.lock().expect("project input") = None;
    }
}

pub(super) fn source(
    input: &ProjectInput,
    session: &dyn SessionHandle,
    quote: &str,
) -> Result<(Provenance, Option<otto_core::model::InputTransport>), &'static str> {
    let missing = "no matching current, durably admitted user input";
    if session.path().is_empty() {
        return Err(missing);
    }
    let context: ReviewContext = session
        .custom_data(CONTEXT_CUSTOM_TYPE)
        .and_then(|data| serde_json::from_str(&data).ok())
        .ok_or(missing)?;
    let start = input.0.lock().expect("project input").ok_or(missing)?;
    let messages = session.messages();
    let mut users = messages
        .get(start..)
        .ok_or(missing)?
        .iter()
        .filter(|m| m.role == Role::User);
    let message = users.next().ok_or(missing)?;
    if users.next().is_some() {
        return Err(missing);
    }
    let original = message.text();
    if message.id.is_empty()
        || context.trusted_user_messages.last() != Some(&original)
        || !original.contains(quote)
    {
        return Err(missing);
    }
    Ok((
        Provenance {
            origin: Some(Origin::Model),
            session_id: session.header().id,
            message_ids: vec![message.id.clone()],
            ..Default::default()
        },
        message.input_provenance.map(|p| p.transport),
    ))
}

#[derive(Clone)]
pub(crate) struct ProjectLearning {
    pub input: Arc<ProjectInput>,
    pub session: Arc<dyn SessionHandle>,
    pub approvals: Arc<crate::approval::Service>,
    pub workspace: String,
}

impl ProjectLearning {
    pub(super) async fn capture(
        &self,
        service: &Service,
        user_scope: &Scope,
        mut proposal: ProposeRequest,
        cancel: &CancellationToken,
        local: bool,
    ) -> ToolResult {
        if proposal.text.trim().is_empty() {
            return error_result("project convention text cannot be empty");
        }
        let (source, transport) = match source(&self.input, self.session.as_ref(), &proposal.text) {
            Ok(source) => source,
            Err(error) => return error_result(error),
        };
        proposal.source = source;
        let local = transport.map_or(local, |t| t == otto_core::model::InputTransport::Local);
        if proposal.key.is_empty() {
            return error_result("a stable project convention key is required");
        }
        let mut automatic = true;
        match service.get_by_key(&crate::memory::RecordKey {
            scope: proposal.scope.clone(),
            kind: proposal.kind.clone(),
            key: proposal.key.clone(),
        }) {
            Ok(record) => {
                if !proposal.target_id.is_empty()
                    && (proposal.target_id != record.id
                        || proposal.base_revision != record.revision)
                {
                    return error_result(
                        "the named target and revision do not match this convention's current key",
                    );
                }
                if record.text == proposal.text {
                    return text_result(
                        "Previously processed: the same project convention already exists.",
                    );
                }
                if record.rebind_required()
                    || !crate::memory::evidence::read(&record.metadata)
                        .unwrap_or_default()
                        .is_empty()
                {
                    return error_result(
                        "use a reviewed update with explicit evidence for this record",
                    );
                }
                automatic = record
                    .metadata
                    .get(crate::memory::PROJECT_CORRECTION)
                    .is_some_and(|v| v == "1");
                proposal.action = crate::memory::CandidateAction::Update;
                proposal.target_id = record.id;
                proposal.base_revision = record.revision;
            }
            Err(error)
                if error.is(crate::memory::ErrorKind::NotFound)
                    && proposal.target_id.is_empty() => {}
            Err(error) => return error_result(error),
        }
        let proposed = if automatic {
            proposal
                .metadata
                .insert(crate::memory::PROJECT_CORRECTION.into(), "1".into());
            service.propose_project_correction(&proposal)
        } else {
            service.propose(&proposal).and_then(|items| {
                items
                    .into_iter()
                    .next()
                    .ok_or_else(|| crate::memory::Error::new(crate::memory::ErrorKind::Unavailable))
            })
        };
        let candidate = match proposed {
            Ok(candidate) => candidate,
            Err(error) => return error_result(error),
        };
        let reference = CandidateRef {
            id: candidate.id.clone(),
            scope: proposal.scope.clone(),
        };
        if candidate.state != CandidateState::Pending {
            return text_result(format!(
                "Previously processed this correction: {}",
                candidate.state.as_str()
            ));
        }
        let scopes = [user_scope.clone(), proposal.scope.clone()];
        if let Err(error) = crate::memory::approval::await_project_review(
            &self.approvals,
            &self.workspace,
            &scopes,
            &candidate,
            cancel,
        )
        .await
        {
            return error_result(error);
        }
        let candidate = match service.get_candidate(&reference) {
            Ok(candidate) => candidate,
            Err(error) => return error_result(error),
        };
        if candidate.state != CandidateState::Accepted {
            return text_result(format!(
                "Project correction {}: {}. No confirmed save.",
                candidate.id,
                candidate.state.as_str()
            ));
        }
        let result_id = if candidate.result_record_id.is_empty() {
            proposal.target_id
        } else {
            candidate.result_record_id
        };
        let record = match service.get(&RecordRef {
            scope: proposal.scope,
            id: result_id,
        }) {
            Ok(record) => record,
            Err(error) => return error_result(error),
        };
        if record.revision != candidate.result_revision || !record.effective(chrono::Utc::now()) {
            return text_result(
                "This project memory has since changed; read its current revision.",
            );
        }
        if let Err(error) = service.refresh_indexes() {
            return error_result(error);
        }
        let root = if local {
            let Some(dir) = service.directory() else {
                return error_result("project memory committed; file location unavailable");
            };
            dir.to_path_buf()
        } else {
            PathBuf::from("~/.otto/memory")
        };
        let record_path = root.join("records").join(format!("{}.md", record.id));
        let index_path = root
            .join("workspaces")
            .join(crate::memory::files::scope_directory(&record.scope.id))
            .join("MEMORY.md");
        let mut result = text_result(format!(
            "Saved project memory: {}\nscope={}/{} id={} revision={}\n{}record: {}\nindex: {}",
            record.text,
            record.scope.namespace,
            record.scope.id,
            record.id,
            record.revision,
            if local { "" } else { "On the Otto server, " },
            record_path.display(),
            index_path.display()
        ));
        if !local {
            use std::fmt::Write as _;
            let _ = write!(
                result.content,
                "\nScoped read: GET /v1/sessions/{}/memory/records/{}",
                self.session.header().id,
                record.id
            );
        }
        result.persisted = Some(PersistedOverride::turn(format!(
            "Saved project memory {}",
            record.id
        )));
        result
    }
}
