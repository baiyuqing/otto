//! Replacement runners, controller construction and the free functions that build them.

use super::lifecycle::ReplacementCommit;
use super::*;
use otto_transcript::PiError;

impl Controller {
    pub(crate) fn current_runtime(&self) -> Result<Runtime, String> {
        let info = self
            .lock()
            .current
            .as_ref()
            .map(|current| current.info.clone())
            .ok_or_else(|| CLOSED.to_string())?;
        self.current_runtime_from_info(info)
    }

    pub(super) fn current_runtime_from_info(&self, info: RuntimeInfo) -> Result<Runtime, String> {
        let mut runtime = self.replacement_runtime(&metadata_of(&info))?;
        runtime.thinking = info.thinking;
        Ok(runtime)
    }

    /// The two gates before every replacement: persistence must be enabled, and
    /// the boundary must be open both before and after resolving.
    pub(super) fn replacement_runtime(
        &self,
        metadata: &RuntimeMetadata,
    ) -> Result<Runtime, String> {
        if !self.dynamic_content {
            return Err(PERSISTENCE_DISABLED.to_string());
        }
        resolve_replacement(&self.builder, metadata)
    }

    /// A new session and runner for an already-resolved runtime. Every failure
    /// closes what it built.
    pub(super) async fn fresh_replacement(&self, runtime: &Runtime) -> Result<Current, String> {
        let session = self.builder.create_session(runtime)?;
        attach_runner(&self.builder, session, runtime).await
    }

    /// Resume conversation state with the model and reasoning effort the
    /// session recorded, keeping the active selection when it recorded none
    /// or its model can no longer be resolved.
    pub(super) async fn resumed_replacement(
        &self,
        path: &Path,
    ) -> Result<(Current, Vec<String>), String> {
        if !self.dynamic_content {
            return Err(PERSISTENCE_DISABLED.to_string());
        }
        let runtime = self.current_runtime()?;
        open_current(&self.builder, path, &runtime, false)
            .await
            .map_err(|error| error.to_string())
    }

    /// Installs the replacement and closes what it displaced. A close that
    /// arrived while the replacement was building closes the replacement too.
    pub(super) fn commit(
        &self,
        replacement: Current,
        admission: Admission<'_>,
    ) -> Result<String, String> {
        let path = replacement.path();
        let outcome = {
            let mut state = self.lock();
            state.install_replacement(replacement, admission.generation)
        };
        match outcome {
            ReplacementCommit::Rejected(candidate) => {
                let _ = candidate.discard();
                drop(admission);
                Err(CLOSED.to_string())
            }
            ReplacementCommit::Installed(displaced) => {
                let close_error = displaced.and_then(|current| current.discard().err());
                drop(admission);
                match close_error {
                    Some(error) => Err(self.builder.redact_error(&error, None)),
                    None => Ok(path),
                }
            }
        }
    }

    // ---- the `otto serve` factories ----

    /// A controller over a brand new session. There is nothing to replace, so
    /// the built session and runner become the controller's first `Current`
    /// directly.
    ///
    /// The caller has already confirmed the redaction boundary is open, so
    /// `dynamic_content` is true for every controller built this way.
    pub async fn create(builder: Arc<Builder>, runtime: &Runtime) -> Result<Self, String> {
        let session = builder.create_session(runtime)?;
        let current = attach_runner(&builder, session, runtime).await?;
        Ok(Self::from_current(builder, current))
    }

    pub async fn create_with_receipt(
        builder: Arc<Builder>,
        runtime: &Runtime,
        id: String,
        request_id: &str,
    ) -> Result<Self, String> {
        let session = builder.create_session_with_id(runtime, id)?;
        otto_transcript::Session::append_custom(
            &session,
            "otto.session_command",
            &serde_json::json!({"schemaVersion":1,"command":"create","requestId":request_id})
                .to_string(),
        )
        .await
        .map_err(|error| error.to_string())?;
        let current = attach_runner(&builder, session, runtime).await?;
        Ok(Self::from_current(builder, current))
    }

    pub fn session_custom_data(&self, kind: &str) -> Option<String> {
        self.lock()
            .current
            .as_ref()?
            .session
            .handle()
            .custom_data(kind)
    }

    pub async fn write_session_command_receipt(&self, request_id: &str) -> Result<(), String> {
        let session = self.lock().current.as_ref().ok_or(CLOSED)?.session.clone();
        otto_transcript::Session::append_custom(
            &session,
            "otto.session_command",
            &serde_json::json!({"schemaVersion":1,"command":"create","requestId":request_id})
                .to_string(),
        )
        .await
        .map_err(|error| error.to_string())
    }

    /// A controller over the session file at `path`, with the repair warnings
    /// activating it produced.
    pub async fn open(builder: Arc<Builder>, path: &Path) -> Result<(Self, Vec<String>), String> {
        Self::open_classified(builder, path)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn open_classified(
        builder: Arc<Builder>,
        path: &Path,
    ) -> Result<(Self, Vec<String>), PiError> {
        let runtime = otto_assembly::startup::initial_runtime(&builder).map_err(PiError::other)?;
        let (current, warnings) = open_current(&builder, path, &runtime, true).await?;
        Ok((Self::from_current(builder, current), warnings))
    }

    pub(super) fn from_current(builder: Arc<Builder>, current: Current) -> Self {
        Self {
            builder,
            dynamic_content: true,
            sandbox: None,
            state: Mutex::new(State::new(current)),
            input_journal_writes: Arc::new(Mutex::new(())),
            close_signal: Condvar::new(),
            close_cancel: CancellationToken::new(),
            notices: Arc::new(notices::Notices::new()),
            wake_replies: notices::Notices::new(),
            approval_control: tokio::sync::Mutex::new(()),
            bell: std::sync::atomic::AtomicBool::new(false),
            herdr: std::sync::RwLock::new(None),
            trace_cache: trace::TraceCache::default(),
            observer_cache: task_observer::ObserverCache::default(),
        }
    }
}

/// The boundary half of the replacement gates, without a controller to read
/// `dynamic_content` from: the persistence gate stays with the caller.
fn resolve_replacement(builder: &Builder, metadata: &RuntimeMetadata) -> Result<Runtime, String> {
    if !builder.boundary_allows_dynamic(None) {
        return Err(SESSION_OPERATION_UNAVAILABLE.to_string());
    }
    let runtime = builder.resolve_session(metadata)?;
    if !builder.boundary_allows_dynamic(Some(&runtime)) {
        return Err(SESSION_OPERATION_UNAVAILABLE.to_string());
    }
    Ok(runtime)
}

/// Builds the runner for `session` and pairs them into a [`Current`]. Every
/// failure closes what it built.
async fn attach_runner(
    builder: &Arc<Builder>,
    session: SharedSession,
    runtime: &Runtime,
) -> Result<Current, String> {
    let runner = match builder.build_runner(&session, runtime).await {
        Ok(runner) => Arc::new(runner),
        Err(error) => {
            let _ = session.close();
            return Err(error);
        }
    };
    if let Err(error) = builder.update_session_runtime(&session, runtime) {
        runner.close();
        session.close_resources().await;
        let _ = session.close();
        return Err(error);
    }
    Ok(Current::build(
        session,
        runner,
        builder.runtime_info(runtime),
    ))
}

/// Pins and activates conversation history with the session's recorded model
/// and reasoning effort; `fallback` applies when it recorded none or its model
/// no longer resolves. `process_overrides` keeps `--model`, `OTTO_MODEL` and
/// `--thinking` ahead of the recorded selection.
async fn open_current(
    builder: &Arc<Builder>,
    path: &Path,
    fallback: &Runtime,
    process_overrides: bool,
) -> Result<(Current, Vec<String>), PiError> {
    let create_lease = builder
        .create_lease()
        .map_err(|error| PiError::other(builder.redact_error(&error, None)))?;
    // A lease-managed open can block up to 7*lease_seconds/6 (35s at the
    // default 30s lease) waiting out another host's holder; run it on a
    // blocking thread so it does not stall this async task's runtime worker.
    let session_root = builder.session_root.clone();
    let storage = Arc::clone(&builder.storage);
    let workspace = builder.workspace_path.clone();
    let blocking_path = path.to_path_buf();
    let logger = Arc::clone(&builder.logger);
    let prepared = tokio::task::spawn_blocking(move || {
        // Runs before the open, so the lease can change in between; that
        // makes the log line inaccurate, not the open. Terminal frontends
        // discard the logger, so this reaches stderr only for `otto acp`
        // and `otto serve`.
        if let Some(wait) = storage
            .sessions()
            .lease_wait(&blocking_path.to_string_lossy())
        {
            logger.warn(
                "session_lease_wait",
                &[
                    ("seconds", wait.seconds.to_string()),
                    ("host", wait.host),
                    ("pid", wait.pid.to_string()),
                ],
            );
        }
        storage.sessions().prepare_listed(
            &session_root,
            &workspace,
            &blocking_path.to_string_lossy(),
            create_lease,
        )
    })
    .await
    .map_err(|error| PiError::other(format!("session open task panicked: {error}")))?
    .map_err(|error| {
        PiError::with_message(error.kind(), builder.redact_error(&error.to_string(), None))
    })?;
    let (selected, selection_warning) =
        recorded_runtime(builder, &prepared.info(), fallback, process_overrides);
    let runtime = &selected;
    if !builder.boundary_allows_dynamic(Some(runtime)) {
        let _ = prepared.close();
        return Err(PiError::other(SESSION_OPERATION_UNAVAILABLE));
    }
    let prepared = prepared.with_replayable(crate::retry_safety::is_replayable);
    let (session, warnings) = tokio::task::spawn_blocking(move || prepared.activate())
        .await
        .map_err(|error| PiError::other(format!("session activation task panicked: {error}")))?
        .map_err(|error| PiError::other(builder.redact_error(&error, Some(runtime))))?;
    let warnings = warnings
        .into_iter()
        .map(|warning| builder.redact_error(&warning.message, Some(runtime)))
        .chain(selection_warning)
        .collect();
    let session = SharedSession::new(session);
    let current = attach_runner(builder, session, runtime)
        .await
        .map_err(PiError::other)?;
    Ok((current, warnings))
}

/// The runtime a session reopens with: its recorded selection, or `fallback`
/// with a warning when that selection no longer resolves.
fn recorded_runtime(
    builder: &Builder,
    info: &otto_transcript::SessionInfo,
    fallback: &Runtime,
    process_overrides: bool,
) -> (Runtime, Option<String>) {
    let recorded = otto_assembly::builder::RecordedSelection::from_info(info);
    if !recorded.has_selector() {
        return (fallback.clone(), None);
    }
    match builder.resolve_recorded(&recorded, process_overrides) {
        Ok(runtime) => (runtime, None),
        Err(error) => {
            let warning = builder.redact_error(
                &format!(
                    "session model {} is unavailable ({error}); using {}",
                    recorded.runtime.profile, fallback.model_selector
                ),
                Some(fallback),
            );
            (fallback.clone(), Some(warning))
        }
    }
}
