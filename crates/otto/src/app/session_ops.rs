//! Session rename, replacement, listing, resume, fork and archive.

use super::*;
use otto_core::session::{PiError, PiErrorKind};

impl Controller {
    pub fn rename_session(&self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(INVALID_SESSION_NAME.to_string());
        }
        let _admission = self.begin_replacement()?;
        if !self.dynamic_content {
            return Err(PERSISTENCE_DISABLED.to_string());
        }
        let session = self
            .lock()
            .current
            .as_ref()
            .map(|current| current.session.clone())
            .ok_or_else(|| CLOSED.to_string())?;
        session
            .rename(name)
            .map_err(|error| self.builder.redact_error(&error, None))
    }

    /// Session replacement shares the ordinary operation's admission rule.
    pub(super) fn begin_replacement(&self) -> Result<Admission<'_>, String> {
        self.begin_operation()
    }

    /// Refuses an operation that would create, fork, archive or delete a
    /// transcript file while transcripts are encrypted: those paths would
    /// write or move plaintext session files.
    pub(super) fn refuse_with_passphrase_transcripts(&self) -> Result<(), String> {
        if self.builder.passphrase_transcripts() {
            return Err(encrypted_transcripts::ENCRYPTED_SESSION_MANAGEMENT_UNAVAILABLE.into());
        }
        Ok(())
    }

    /// The passphrase holder an encrypted-transcript process resumes through.
    fn encrypted_transcripts(&self) -> Result<Arc<dyn EncryptedTranscripts>, String> {
        self.encrypted_transcripts.clone().ok_or_else(|| {
            encrypted_transcripts::ENCRYPTED_SESSION_MANAGEMENT_UNAVAILABLE.to_string()
        })
    }

    pub async fn new_session(&self) -> Result<(), String> {
        self.refuse_with_passphrase_transcripts()?;
        let admission = self.begin_replacement()?;
        let runtime = self.current_runtime()?;
        let replacement = self.fresh_replacement(&runtime).await?;
        self.commit(replacement, admission)?;
        Ok(())
    }

    /// Discards the resume result the line frontend does not use.
    pub async fn switch_model(&self, selector: &str) -> Result<(), String> {
        self.switch_model_result(selector).await.map(|_| ())
    }

    pub async fn switch_model_result(&self, selector: &str) -> Result<ResumeResult, String> {
        let admission = self.begin_replacement()?;
        if !self.dynamic_content {
            return Err(MODEL_SWITCH_UNAVAILABLE.to_string());
        }
        let runtime = self.builder.resolve_model(selector)?;
        if !self.builder.boundary_allows_dynamic(Some(&runtime)) {
            return Err(SESSION_OPERATION_UNAVAILABLE.to_string());
        }
        let session = self
            .lock()
            .current
            .as_ref()
            .map(|current| current.session.clone())
            .ok_or_else(|| CLOSED.to_string())?;
        let runner = Arc::new(self.builder.build_runner_quiet(&session, &runtime).await?);
        if let Err(error) = self.builder.update_session_runtime(&session, &runtime) {
            runner.close();
            return Err(error);
        }
        let path = session.path();
        {
            let mut state = self.lock();
            let current = state.current.as_mut().ok_or_else(|| CLOSED.to_string())?;
            current.info = self.builder.runtime_info(&runtime);
            let old = std::mem::replace(&mut current.runner, runner);
            old.close();
        }
        drop(admission);
        self.refresh_herdr_metadata();
        Ok(ResumeResult {
            session_path: path,
            warnings: Vec::new(),
        })
    }

    /// Rows carry `current` for the file already open.
    pub fn list_sessions(&self, limit: usize) -> Result<ListResult, String> {
        if self.lock().is_closed() {
            return Err(CLOSED.to_string());
        }
        if !self.dynamic_content {
            return Err(PERSISTENCE_DISABLED.to_string());
        }
        let limit = limit.clamp(1, MAX_LIST_SESSIONS);
        let current_path = self
            .lock()
            .current
            .as_ref()
            .map(|current| current.session.path())
            .unwrap_or_default();
        if self.builder.passphrase_transcripts() {
            let mut result = self.encrypted_transcripts()?.list(limit)?;
            let current = canonical_session_path(&current_path);
            for row in &mut result.sessions {
                row.current = canonical_session_path(&row.path) == current;
            }
            return Ok(result);
        }
        let session_root = self.builder.session_root.clone();
        self.builder
            .storage
            .sessions()
            .list(
                &session_root,
                &self.builder.workspace_path,
                &current_path,
                limit,
            )
            .map_err(|error| self.builder.redact_error(&error.to_string(), None))
    }

    /// Resuming the session already in force is a no-op that reports its path.
    /// The `.jsonl.ottoenc` suffix selects the encrypted path: an
    /// encrypted-transcript process resumes only such files, and any other
    /// process rejects them.
    pub async fn resume_session(&self, path: &str) -> Result<ResumeResult, String> {
        let encrypted = if self.builder.passphrase_transcripts() {
            if !is_encrypted_transcript(path) {
                return Err(ENCRYPTED_RESUME_TARGET.to_string());
            }
            Some(self.encrypted_transcripts()?)
        } else if is_encrypted_transcript(path) {
            return Err(ENCRYPTED_RESUME_REQUIRES_KEY.to_string());
        } else {
            None
        };
        let requested = canonical_session_path(path);
        let admission = self.begin_replacement()?;
        if !self.dynamic_content {
            return Err(PERSISTENCE_DISABLED.to_string());
        }
        {
            let state = self.lock();
            if let Some(current) = state.current.as_ref()
                && !requested.is_empty()
                && requested == current.canonical_path()
            {
                return Ok(ResumeResult {
                    session_path: current.path(),
                    warnings: Vec::new(),
                });
            }
        }
        let (replacement, warnings) = match encrypted {
            Some(transcripts) => (
                self.encrypted_replacement(transcripts, path).await?,
                Vec::new(),
            ),
            None => self.resumed_replacement(Path::new(path)).await?,
        };
        let workspace_before = self
            .lock()
            .current
            .as_ref()
            .map(|current| current.workspace.clone())
            .unwrap_or_default();
        if replacement.path().is_empty() {
            let _ = replacement.discard();
            return Err("replacement session path is required".to_string());
        }
        if replacement.workspace != workspace_before {
            let _ = replacement.discard();
            return Err(
                "replacement session workspace does not match current workspace".to_string(),
            );
        }
        let path = self.commit(replacement, admission)?;
        Ok(ResumeResult {
            session_path: path,
            warnings,
        })
    }

    /// The places the current session can be forked, oldest first. A session
    /// with no file yet has none.
    pub fn fork_points(&self) -> Result<Vec<otto_core::session::ForkPoint>, String> {
        self.refuse_with_passphrase_transcripts()?;
        let path = {
            let state = self.lock();
            if state.is_closed() {
                return Err(CLOSED.to_string());
            }
            if !self.dynamic_content {
                return Err(PERSISTENCE_DISABLED.to_string());
            }
            state
                .current
                .as_ref()
                .map(|current| current.session.path())
                .unwrap_or_default()
        };
        if path.is_empty() {
            return Ok(Vec::new());
        }
        self.builder
            .session_fork_points(&path)
            .map_err(|error| self.builder.redact_error(&error, None))
    }

    /// Writes a new session forked from the current one, stopping before the
    /// turn the user message `before` opens, or at the last turn boundary
    /// without `before`. The current session is unchanged and stays open.
    pub fn fork_file(&self, before: Option<&str>) -> Result<otto_session::Forked, ForkFailure> {
        self.fork_file_with_id(before, None, None)
    }

    pub fn fork_file_with_id(
        &self,
        before: Option<&str>,
        id: Option<&str>,
        request_id: Option<&str>,
    ) -> Result<otto_session::Forked, ForkFailure> {
        self.refuse_with_passphrase_transcripts()
            .map_err(ForkFailure::Failed)?;
        let path = {
            let state = self.lock();
            if state.is_closed() {
                return Err(ForkFailure::Failed(CLOSED.to_string()));
            }
            if !self.dynamic_content {
                return Err(ForkFailure::Failed(PERSISTENCE_DISABLED.to_string()));
            }
            state
                .current
                .as_ref()
                .map(|current| current.session.path())
                .unwrap_or_default()
        };
        if path.is_empty() {
            return Err(ForkFailure::Failed(NOTHING_TO_FORK.to_string()));
        }
        (if let Some(id) = id {
            self.builder
                .fork_session_file_with_id(&path, before, id, request_id)
        } else {
            self.builder.fork_session_file(&path, before)
        })
        .map_err(|error| match error {
            otto_core::session::ForkError::InvalidPoint(_) => {
                ForkFailure::InvalidPoint(error.to_string())
            }
            otto_core::session::ForkError::Session(error) => {
                ForkFailure::Failed(self.builder.redact_error(&error.to_string(), None))
            }
        })
    }

    /// Forks the current session (see [`Controller::fork_file`]) and switches
    /// to the fork. Returns the switch result and the prompt the fork stops
    /// before, for the editor.
    pub async fn fork_session(
        &self,
        before: Option<&str>,
    ) -> Result<(ResumeResult, Option<String>), String> {
        if self.lock().is_busy() {
            return Err(PROMPT_ACTIVE.to_string());
        }
        let forked = self.fork_file(before).map_err(|error| error.to_string())?;
        let result = self.resume_session(&forked.path.to_string_lossy()).await?;
        Ok((result, forked.point.map(|point| point.prompt)))
    }

    /// Archiving the current session delegates so a picker row behaves like
    /// `/archive`.
    pub async fn archive_session(&self, path: &str) -> Result<ArchiveResult, String> {
        self.archive_session_classified(path)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn archive_session_classified(&self, path: &str) -> Result<ArchiveResult, PiError> {
        self.refuse_with_passphrase_transcripts()
            .map_err(PiError::other)?;
        let requested = canonical_session_path(path);
        let is_current = {
            let state = self.lock();
            if state.is_closed() {
                return Err(PiError::with_message(PiErrorKind::Closed, CLOSED));
            }
            if !self.dynamic_content {
                return Err(PiError::other(PERSISTENCE_DISABLED));
            }
            if state.is_busy() {
                return Err(PiError::with_message(PiErrorKind::Busy, PROMPT_ACTIVE));
            }
            state.current.as_ref().is_some_and(|current| {
                !requested.is_empty() && requested == current.canonical_path()
            })
        };
        if is_current {
            return self
                .archive_admitted(self.admit_session_operation()?)
                .await
                .map_err(PiError::other);
        }
        let session_root = self.builder.session_root.clone();
        self.builder
            .storage
            .sessions()
            .archive(&session_root, &self.builder.workspace_path, path)
            .map_err(|error| {
                PiError::with_message(
                    error.kind(),
                    self.builder.redact_error(&error.to_string(), None),
                )
            })
    }

    /// The replacement is built before the archive move, so every failure path
    /// leaves the current session intact. The move is the last and only
    /// committed state change.
    ///
    /// Archiving ends the session, so its outstanding timers end with it:
    /// `sessionfs::archive` removes the sidecar and the registry is cleared
    /// here. The clear runs only after the move succeeds, because a refused
    /// archive leaves the session running and its timers must survive. It also
    /// runs before the swap, so a timer that fires between the two cannot write
    /// the sidecar back.
    pub async fn archive_current_session(&self) -> Result<ArchiveResult, String> {
        self.refuse_with_passphrase_transcripts()?;
        self.archive_admitted(self.begin_replacement()?).await
    }

    async fn archive_admitted(&self, admission: Admission<'_>) -> Result<ArchiveResult, String> {
        let (session, path, info) = {
            let state = self.lock();
            let current = state.current.as_ref().ok_or_else(|| CLOSED.to_string())?;
            (
                current.session.clone(),
                current.session.path(),
                current.info.clone(),
            )
        };
        if path.is_empty() {
            return Err(PERSISTENCE_DISABLED.to_string());
        }
        let runtime = self.current_runtime_from_info(info)?;
        let replacement = self.fresh_replacement(&runtime).await?;
        match session.archive(&self.builder.session_root, &self.builder.workspace_path) {
            Ok(result) => {
                if let Some(reminders) = self.reminders() {
                    reminders.clear();
                }
                self.commit(replacement, admission)?;
                Ok(result)
            }
            Err(error) => {
                let _ = replacement.discard();
                Err(self
                    .builder
                    .redact_error(&error.to_string(), Some(&runtime)))
            }
        }
    }

    // ---- tasks and wake ----
}
