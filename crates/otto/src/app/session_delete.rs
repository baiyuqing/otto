//! Irreversible session removal, separate from append-only archive.
use super::*;
use otto_core::session::{PiError, PiErrorKind};

impl Controller {
    /// Permanently removes a session listed in this workspace. A current
    /// session is replaced first; an active prompt or writer is never cancelled.
    pub async fn delete_session(&self, path: &str) -> Result<(), String> {
        self.delete_session_classified(path)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn delete_session_classified(&self, path: &str) -> Result<(), PiError> {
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
            state
                .current
                .as_ref()
                .is_some_and(|current| current.canonical_path() == requested)
        };
        if is_current {
            let current_path = self.info().session_path;
            if otto_platform::fsops::clean_go_path(path)
                != otto_platform::fsops::clean_go_path(&current_path)
            {
                return Err(PiError::other(
                    "permanent delete requires the listed session path, not a path alias",
                ));
            }
            return self.delete_current_classified().await;
        }
        let _admission = self.admit_session_operation()?;
        let session_root = self.builder.session_root.clone();
        self.builder
            .storage
            .sessions()
            .permanent_delete(&session_root, &self.builder.workspace_path, path)
            .map_err(|error| {
                PiError::with_message(
                    error.kind(),
                    self.builder.redact_error(&error.to_string(), None),
                )
            })
    }

    /// Prepares a replacement before irreversible removal. Only idle sessions
    /// are admitted. Cleanup failures are errors, never successful deletion.
    pub async fn delete_current_session(&self) -> Result<(), String> {
        self.delete_current_classified()
            .await
            .map_err(|error| error.to_string())
    }

    async fn delete_current_classified(&self) -> Result<(), PiError> {
        self.refuse_with_passphrase_transcripts()
            .map_err(PiError::other)?;
        let admission = self.admit_session_operation()?;
        if !self.dynamic_content {
            return Err(PiError::other(PERSISTENCE_DISABLED));
        }
        let (session, path, info) = {
            let state = self.lock();
            let current = state
                .current
                .as_ref()
                .ok_or_else(|| PiError::with_message(PiErrorKind::Closed, CLOSED))?;
            (
                current.session.clone(),
                current.session.path(),
                current.info.clone(),
            )
        };
        if path.is_empty() {
            return Err(PiError::other(PERSISTENCE_DISABLED));
        }
        if self
            .subagent_tasks()
            .is_some_and(|tasks| tasks.list().iter().any(|task| !task.status.is_final()))
        {
            return Err(PiError::with_message(PiErrorKind::Busy, PROMPT_ACTIVE));
        }
        let runtime = self
            .current_runtime_from_info(info)
            .map_err(PiError::other)?;
        let replacement = self
            .fresh_replacement(&runtime)
            .await
            .map_err(PiError::other)?;
        let delete =
            || session.permanent_delete(&self.builder.session_root, &self.builder.workspace_path);
        let result = match self.reminders() {
            Some(reminders) => reminders.deleting_session(delete),
            None => delete(),
        };
        match result {
            Ok(()) => {
                self.commit(replacement, admission)
                    .map_err(PiError::other)?;
                Ok(())
            }
            Err(error) => {
                let _ = replacement.discard();
                Err(PiError::other(
                    self.builder.redact_error(&error, Some(&runtime)),
                ))
            }
        }
    }
}
