//! Herdr reporting for the controller.

use super::*;

impl Controller {
    /// Starts reporting this session's lifecycle to the Herdr pane that
    /// started the process. `otto_app::run` calls this for the frontends that are
    /// the pane's agent; without it nothing is reported.
    ///
    /// The pane is announced here, not at the first turn: a Herdr pane is
    /// nobody until the agent inside it reports, so Otto would be missing from
    /// the agent list — and unreachable through `herdr agent ...` — until the
    /// user sent a prompt.
    pub fn install_herdr(&self, reporter: Arc<otto_platform::herdr::Reporter>) {
        reporter.ready(&self.herdr_session());
        if let Some(metadata) = self.herdr_metadata() {
            reporter.report_metadata(&metadata);
        }
        *self
            .herdr
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(reporter);
    }

    pub(super) fn herdr_reporter(&self) -> Option<Arc<otto_platform::herdr::Reporter>> {
        self.herdr
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// What Herdr shows and restores for this session. Read without the
    /// [`Controller::info`] snapshot, which clones the transcript.
    pub(super) fn herdr_session(&self) -> otto_platform::herdr::SessionRef {
        let state = self.lock();
        match state.current.as_ref() {
            Some(current) => otto_platform::herdr::SessionRef {
                id: current.session.header().id,
                path: current.path(),
            },
            None => otto_platform::herdr::SessionRef {
                id: String::new(),
                path: String::new(),
            },
        }
    }

    /// The model identifier and approval mode Herdr shows for this session.
    /// Read from the open session's runtime info and the approval settings,
    /// neither of which clones the transcript. `None` without an open session.
    /// An approval mode that cannot be read is `None` in the result.
    pub(super) fn herdr_metadata(&self) -> Option<otto_platform::herdr::Metadata> {
        let (model, header) = {
            let state = self.lock();
            let current = state.current.as_ref()?;
            (current.info.model.clone(), current.session.header())
        };
        let approval = self
            .builder
            .approvals
            .settings(&otto_core::approval::Scope {
                workspace: header.workspace,
                session_id: header.id,
                task_id: String::new(),
                run_id: String::new(),
            })
            .ok()
            .map(|settings| settings.mode());
        Some(otto_platform::herdr::Metadata { model, approval })
    }

    /// Re-reports the metadata after a model switch or approval mode change.
    /// The reporter sends nothing when the values are unchanged.
    pub(super) fn refresh_herdr_metadata(&self) {
        if let Some(reporter) = self.herdr_reporter()
            && let Some(metadata) = self.herdr_metadata()
        {
            reporter.report_metadata(&metadata);
        }
    }
}
