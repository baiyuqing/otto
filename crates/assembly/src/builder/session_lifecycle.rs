//! Builder session resolution, creation and forking.

use super::*;
use otto_random::random_id;

impl Builder {
    /// The text a caller may print for `message`.
    ///
    /// A closed boundary yields the empty string, deliberately, so no
    /// diagnostic escapes when the redaction set is incomplete.
    pub fn redact_error(&self, message: &str, runtime: Option<&Runtime>) -> String {
        let redactor = boundary::secret_redactor(&self.boundary_inputs(), runtime);
        if !redactor.allows_dynamic_content() {
            return String::new();
        }
        redactor.redact_string(message)
    }

    /// Resolves a replacement runtime from the provenance a session carries.
    pub fn resolve_session(&self, metadata: &RuntimeMetadata) -> Result<Runtime, BuildError> {
        let overrides = Overrides {
            model: String::new(),
            provider: String::new(),
            ..self.overrides.clone()
        };
        otto_config::resolve::resolve(
            &self.config,
            &resume_environment(&self.environment),
            &session_defaults(metadata),
            &overrides,
        )
        .map_err(|error| self.redact_error(&error.to_string(), None))
    }

    /// The selector is an explicit override, so its provider, model and
    /// endpoint win over command-line overrides.
    pub fn resolve_model(&self, selector: &str) -> Result<Runtime, BuildError> {
        let overrides = Overrides {
            model: selector.to_string(),
            provider: String::new(),
            base_url: String::new(),
            ..self.overrides.clone()
        };
        otto_config::resolve::resolve(
            &self.config,
            &resume_environment(&self.environment),
            &SessionDefaults::default(),
            &overrides,
        )
        .map_err(|error| self.redact_error(&error.to_string(), None))
    }

    /// Records the resolved provenance on the session when it differs from the
    /// header's.
    pub fn update_session_runtime(
        &self,
        session: &SharedSession,
        runtime: &Runtime,
    ) -> Result<(), BuildError> {
        if !self.boundary_allows_dynamic(Some(runtime)) {
            return Ok(());
        }
        let header = session.header();
        let selector = runtime.model_selector.to_string();
        if header.profile != selector
            || header.provider != runtime.provider_type
            || header.model != runtime.model
        {
            session.update_runtime(&RuntimeMetadata {
                profile: selector,
                provider: runtime.provider_type.clone(),
                model: runtime.model.clone(),
            })?;
        }
        session.record_thinking_level(&runtime.thinking)
    }

    /// The runtime for a session's recorded model and reasoning effort.
    ///
    /// With `process_overrides`, `--model`, `OTTO_MODEL` and `--thinking`
    /// still win, as at process startup; without, as for an in-process
    /// `/resume`, the session's own selection wins. The recorded effort
    /// applies only while the recorded model is the one selected.
    pub fn resolve_recorded(
        &self,
        recorded: &RecordedSelection,
        process_overrides: bool,
    ) -> Result<Runtime, BuildError> {
        let (environment, overrides) = if process_overrides {
            (self.environment.clone(), self.overrides.clone())
        } else {
            (
                resume_environment(&self.environment),
                Overrides {
                    model: String::new(),
                    provider: String::new(),
                    thinking: String::new(),
                    ..self.overrides.clone()
                },
            )
        };
        let mut runtime = otto_config::resolve::resolve(
            &self.config,
            &environment,
            &session_defaults(&recorded.runtime),
            &overrides,
        )
        .map_err(|error| self.redact_error(&error.to_string(), None))?;
        if overrides.thinking.is_empty()
            && let Some(thinking) = recorded.thinking.as_ref()
            && runtime.model_selector.to_string() == recorded.runtime.profile
        {
            runtime.thinking = thinking.clone();
        }
        Ok(runtime)
    }

    /// `Store::create_lazy` defers the file until the first user message, so
    /// starting Otto and quitting without a prompt leaves nothing behind.
    pub fn create_session(&self, runtime: &Runtime) -> Result<SharedSession, BuildError> {
        let id = random_id().map_err(|error| format!("create session id: {error}"))?;
        self.create_session_with_id(runtime, id)
    }

    pub fn create_session_with_id(
        &self,
        runtime: &Runtime,
        id: String,
    ) -> Result<SharedSession, BuildError> {
        let header = Header {
            version: CURRENT_VERSION,
            id,
            workspace: self.workspace_path.clone(),
            provider: runtime.provider_type.clone(),
            profile: runtime.model_selector.to_string(),
            model: runtime.model.clone(),
            created_at: Utc::now(),
        };
        if self.no_session {
            return Ok(SharedSession::memory(header));
        }
        let failover_seconds = self
            .create_lease()
            .map_err(|error| self.redact_error(&error, Some(runtime)))?;
        let session_root = self.session_root.clone();
        let handle = self
            .storage
            .sessions()
            .create_lazy(&session_root, header, failover_seconds)
            .map_err(|error| self.redact_error(&error, Some(runtime)))?;
        Ok(SharedSession::new(handle))
    }
}

impl Builder {
    /// Writes a new session forked from the session file `reference`; see
    /// [`otto_session::SessionRepository::fork`].
    pub fn fork_session_file(
        &self,
        reference: &str,
        before: Option<&str>,
    ) -> Result<otto_session::Forked, otto_transcript::ForkError> {
        let failed = |message: String| {
            otto_transcript::ForkError::Session(otto_transcript::PiError::other(message))
        };
        let id = random_id().map_err(|error| failed(format!("create session id: {error}")))?;
        self.fork_session_file_with_id(reference, before, &id, None)
    }

    pub fn fork_session_file_with_id(
        &self,
        reference: &str,
        before: Option<&str>,
        id: &str,
        request_id: Option<&str>,
    ) -> Result<otto_session::Forked, otto_transcript::ForkError> {
        self.storage
            .sessions()
            .fork(reference, before, id, request_id)
    }

    /// The places the session file `reference` can be forked, oldest first.
    pub fn session_fork_points(
        &self,
        reference: &str,
    ) -> Result<Vec<otto_transcript::ForkPoint>, String> {
        self.storage.sessions().fork_points(reference)
    }
}

/// The model and reasoning effort a session last recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordedSelection {
    pub runtime: RuntimeMetadata,
    /// `None` when the session recorded no effort.
    pub thinking: Option<String>,
}

impl RecordedSelection {
    pub fn from_info(info: &otto_transcript::SessionInfo) -> Self {
        Self {
            runtime: RuntimeMetadata {
                profile: info.profile.clone(),
                provider: info.provider.clone(),
                model: info.model.clone(),
            },
            thinking: info.thinking_recorded.then(|| info.thinking.clone()),
        }
    }

    /// Whether the session recorded a `<provider>/<model_id>` selector.
    pub fn has_selector(&self) -> bool {
        otto_config::ModelSelector::parse(&self.runtime.profile).is_ok()
    }
}

/// The stored session provenance as resolution defaults: the `profile` field
/// counts as a selector only when it parses as one.
pub(crate) fn session_defaults(metadata: &RuntimeMetadata) -> SessionDefaults {
    let model_selector = if otto_config::ModelSelector::parse(&metadata.profile).is_ok() {
        metadata.profile.clone()
    } else {
        String::new()
    };
    SessionDefaults {
        provider: metadata.provider.clone(),
        model: metadata.model.clone(),
        model_selector,
    }
}

#[cfg(test)]
mod tests;
