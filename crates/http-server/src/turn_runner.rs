//! Turn lifecycle on the server: the scheduler host, turn start and approvals.
//!
//! Which turn runs next, the queue, the journal and the wake checks belong to
//! [`otto_controller::TurnScheduler`]. This module is the part that is
//! specific to HTTP: it builds the [`Turn`] objects clients read, records their
//! events and decides how approvals are waited for.

use otto_controller::WakeOperation;
use otto_controller::turn_queue::QueuedPrompt;
use otto_controller::turn_scheduler::{
    BoxFuture, Claim, ClaimKind, ClaimRequest, Discard, QueueRequest, RunResult, ScheduleError,
    TurnHost, TurnScheduler,
};

use super::*;

/// The scheduler of one open session.
pub(super) type SessionScheduler = TurnScheduler<ServeHost>;

/// What `otto serve` gives the scheduler: the turn objects, their events and
/// logs, and the status version.
///
/// The host holds the session weakly, because the session holds the
/// scheduler that holds the host. No method takes the session lock when the
/// scheduler may be called with it held: `changed` only bumps the status
/// version.
pub(super) struct ServeHost {
    server: Arc<Server>,
    session: std::sync::Weak<OpenSession>,
    /// The last wake turn ended in an error that `run_turn` already logged as
    /// `turn_error`. [`TurnHost::wake_failed`] then does not log it again.
    wake_error_logged: std::sync::atomic::AtomicBool,
}

/// The input of a user turn, as the events and the run need it.
struct UserInput {
    text: String,
    images: Vec<Block>,
    channel: Option<Channel>,
    origin: Option<otto_session::origin::Origin>,
    /// The id the user message event and the transcript carry.
    input_id: Option<String>,
    provenance: Option<otto_core::model::InputProvenance>,
}

impl TurnHost for ServeHost {
    type Handle = Arc<Turn>;

    fn restored(&self, prompt: &QueuedPrompt) -> Arc<Turn> {
        let id = if prompt.turn_id.is_empty() {
            new_id().unwrap_or_else(|_| fallback_turn_id(&prompt.input_id))
        } else {
            prompt.turn_id.clone()
        };
        let key = Some(prompt.input_id.clone());
        match self.session.upgrade() {
            Some(session) => self.server.build_turn(&session, id, TRIGGER_USER, "", key),
            None => Arc::new(
                Turn::new(id, TRIGGER_USER, self.server.cancel.child_token())
                    .with_queue_key(prompt.input_id.clone()),
            ),
        }
    }

    fn run_queued(
        &self,
        item: QueueRequest<Arc<Turn>>,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, RunResult> {
        Box::pin(async move {
            let turn = item.handle;
            let Some(session) = self.session.upgrade() else {
                turn.finish(TurnOutcome::Canceled);
                return RunResult::Cancelled;
            };
            self.server.begin_turn(&session, &turn);
            let input = UserInput {
                text: item.text,
                images: item.image.into_iter().collect(),
                channel: item.channel,
                origin: item.origin,
                input_id: Some(item.key),
                provenance: item.input_provenance,
            };
            self.server.announce_user_turn(&turn, &input);
            let result = self
                .server
                .run_user_turn(&session, &turn, input, &cancel)
                .await;
            // A turn that ran for longer than the idle timeout restarts the
            // clock, so a reader can still replay it from the buffer.
            session.touch();
            result
        })
    }

    fn run_wake<'a>(
        &'a self,
        wake: WakeOperation<'a>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, RunResult> {
        Box::pin(async move {
            let Some(session) = self.session.upgrade() else {
                return RunResult::Cancelled;
            };
            let trigger = if wake.resumes_interrupted_turn() {
                TRIGGER_RECOVERY
            } else {
                TRIGGER_TASK
            };
            let id = match self.server.wake_turn_id() {
                Ok(id) => id,
                Err(error) => return RunResult::Error(error),
            };
            let turn = self.server.build_turn(&session, id, trigger, "", None);
            self.server.begin_turn(&session, &turn);
            let mut fields = turn.log_ids();
            fields.push(("trigger", trigger.to_string()));
            if let Some(kind) = session.ctrl.subagent_tasks().and_then(|tasks| {
                tasks
                    .notifications()
                    .snapshot()
                    .into_iter()
                    .find_map(|item| item.kind)
            }) {
                fields.push(("inbox_kind", kind.as_str().to_string()));
            }
            self.server.log.info("turn_started", &fields);
            let result = self
                .server
                .run_turn_until(
                    &session,
                    &turn,
                    Step::Wake(wake),
                    trigger,
                    (None, None),
                    &cancel,
                )
                .await;
            // A wake turn that ran for longer than the idle timeout restarts
            // the clock, so a reader can still replay it from the buffer.
            session.touch();
            // `run_turn` logged the error with the turn id.
            self.wake_error_logged.store(
                matches!(result, RunResult::Error(_)),
                std::sync::atomic::Ordering::SeqCst,
            );
            result
        })
    }

    fn discarded(&self, handle: Arc<Turn>, _reason: Discard) {
        // None of these turns ran. A turn the session closed keeps its saved
        // copy in the journal, so a later open restores it.
        handle.finish(TurnOutcome::Canceled);
    }

    fn changed(&self) {
        self.server.bump_status();
    }

    /// Logs a failure that has no turn: a wake check that failed or a wake
    /// turn that failed before it began. A failure inside a wake turn is
    /// already logged as `turn_error`.
    fn wake_failed(&self, error: &str) {
        if self
            .wake_error_logged
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        self.server
            .log
            .error("wake_turn_error", &[("error", error.to_string())]);
    }
}

/// A turn id for a restored input whose saved copy has none and whose random
/// id could not be drawn: the leading 16 bytes of the input id's SHA-256, in
/// the same form as [`new_id`].
fn fallback_turn_id(input_id: &str) -> String {
    Sha256::digest(input_id.as_bytes())[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The result of an admission the scheduler refused, as the turn routes
/// answer it. A duplicate that is still tracked is the same turn again.
fn admission_error(error: ScheduleError<Arc<Turn>>) -> Result<Arc<Turn>, String> {
    match error {
        ScheduleError::Tracked(turn) => Ok(turn),
        ScheduleError::Delivered => Err(DUPLICATE_INPUT.to_string()),
        ScheduleError::QueueFull => Err(QUEUE_FULL.to_string()),
        ScheduleError::NotPersisted => Err(PROMPT_NOT_PERSISTED.to_string()),
        // The input stays queued and runs; the client still hears the error.
        ScheduleError::CommitUnknown(_) => Err(PROMPT_COMMIT_UNKNOWN.to_string()),
        ScheduleError::Busy | ScheduleError::Closed | ScheduleError::Cancelled => {
            Err(TURN_ACTIVE.to_string())
        }
    }
}

impl Server {
    /// Creates the session's scheduler and starts it. It restores the inputs
    /// saved in the journal and checks for pending notifications.
    pub(super) fn open_scheduler(self: &Arc<Self>, session: &Arc<OpenSession>) {
        let host = Arc::new(ServeHost {
            server: Arc::clone(self),
            session: Arc::downgrade(session),
            wake_error_logged: std::sync::atomic::AtomicBool::new(false),
        });
        let scheduler =
            TurnScheduler::open(Arc::clone(&session.ctrl), host, self.cancel.child_token());
        let _ = session.scheduler.set(scheduler);
    }

    /// The id of a wake turn. A failure ends the wake before it starts, and
    /// dropping the claim leaves the notifications pending.
    fn wake_turn_id(&self) -> Result<String, String> {
        #[cfg(test)]
        if self
            .wake_id_failures
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            return Err("no turn id".to_string());
        }
        new_id()
    }

    pub(super) fn bump_status(&self) {
        self.status_changed.send_modify(|version| *version += 1);
    }

    /// A turn that has not started, wired to the session's logs.
    fn build_turn(
        &self,
        session: &OpenSession,
        id: String,
        trigger: &'static str,
        request_id: &str,
        queue_key: Option<String>,
    ) -> Arc<Turn> {
        let mut turn = Turn::new(id, trigger, self.cancel.child_token())
            .with_log(
                Arc::clone(&self.log),
                &session.ctrl.info().session_id,
                request_id,
            )
            .with_event_log(Arc::clone(&session.events));
        if let Some(key) = queue_key {
            turn = turn.with_queue_key(key);
        }
        Arc::new(turn)
    }

    /// Starts `turn` and makes it the session's latest.
    fn begin_turn(&self, session: &OpenSession, turn: &Arc<Turn>) {
        turn.start_running(session.ctrl.history().len());
        session.lock().set_last_turn(Arc::clone(turn));
        session.touch();
        self.bump_status();
    }

    /// Records the user message and the start of a user turn.
    fn announce_user_turn(&self, turn: &Turn, input: &UserInput) {
        let mut user_event = WireEvent::user_message(&input.text, !input.images.is_empty());
        user_event.input_id = input.input_id.clone().unwrap_or_default();
        user_event.input_provenance = input.provenance;
        turn.push_event(user_event);
        let mut fields = turn.log_ids();
        fields.push(("trigger", TRIGGER_USER.to_string()));
        self.log.info("turn_started", &fields);
    }

    /// Runs the user turn `input` as `turn`. The scheduler or the caller has
    /// set the next input id and provenance.
    async fn run_user_turn(
        self: &Arc<Self>,
        session: &Arc<OpenSession>,
        turn: &Arc<Turn>,
        input: UserInput,
        cancel: &CancellationToken,
    ) -> RunResult {
        let first = if input.images.is_empty() {
            Step::Text(&input.text)
        } else {
            Step::Images(&input.text, input.images)
        };
        self.run_turn_until(
            session,
            turn,
            first,
            TRIGGER_USER,
            (input.channel, input.origin),
            cancel,
        )
        .await
    }

    /// [`Self::run_turn`], and the turn is cancelled when `cancel`, the
    /// scheduler's token for it, is.
    fn run_turn_until<'a>(
        self: &'a Arc<Self>,
        session: &'a Arc<OpenSession>,
        turn: &'a Arc<Turn>,
        first: Step<'a>,
        trigger: &'static str,
        (channel, origin): (Option<Channel>, Option<otto_session::origin::Origin>),
        cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, RunResult> {
        Box::pin(async move {
            let mut run = self.run_turn(session, turn, first, trigger, channel, origin);
            tokio::select! {
                result = &mut run => result,
                () = cancel.cancelled() => {
                    turn.cancel();
                    run.await
                }
            }
        })
    }

    /// Runs `first` and its approval retries as `turn`, then finishes it. The
    /// error text is redacted before it reaches the turn frame, the summary
    /// or the log.
    pub(super) fn run_turn<'a>(
        self: &'a Arc<Self>,
        session: &'a Arc<OpenSession>,
        turn: &'a Arc<Turn>,
        first: Step<'a>,
        trigger: &'static str,
        channel: Option<Channel>,
        origin: Option<otto_session::origin::Origin>,
    ) -> BoxFuture<'a, RunResult> {
        // Keep the full agent/review future out of the futures that only
        // decide whether a turn can run.
        Box::pin(async move {
            let cancel = turn.cancel_token();
            let result = {
                let mut buffer = turn.emitter();
                // The agent_error frame carries the same provider error that
                // turn_end carries redacted.
                let mut emit = |event: Event| match event {
                    Event::AgentError { message } => buffer(Event::AgentError {
                        message: session.ctrl.redact_error(&message),
                    }),
                    event @ Event::ApprovalChanged { .. } => {
                        buffer(event);
                        self.bump_status();
                    }
                    event => buffer(event),
                };
                let (server, open, running, token) = (&**self, &**session, &**turn, &cancel);
                session
                    .ctrl
                    .run_with_channel(first, channel, origin, &mut emit, &cancel, |request| {
                        server.wait_for_approval(open, running, token, request)
                    })
                    .await
            };
            let outcome = match result {
                Ok(Stop::EndTurn) => TurnOutcome::Ok,
                Ok(Stop::Cancelled) => TurnOutcome::Canceled,
                Err(error) if error.is_cancelled() => TurnOutcome::Canceled,
                Err(error) => TurnOutcome::Error(session.ctrl.redact_error(&error.to_string())),
            };
            let status = outcome.status();
            let error = match &outcome {
                TurnOutcome::Error(message) => Some(message.clone()),
                TurnOutcome::Ok | TurnOutcome::Canceled => None,
            };
            let run_result = match &outcome {
                TurnOutcome::Ok => RunResult::Completed,
                TurnOutcome::Canceled => RunResult::Cancelled,
                TurnOutcome::Error(message) => RunResult::Error(message.clone()),
            };
            // Clear native per-turn input before the scheduler releases the
            // session to the next turn.
            session.ctrl.set_next_input_id(None);
            let elapsed = turn.finish(outcome);
            self.bump_status();
            if let Some(message) = error {
                let mut fields = turn.log_ids();
                fields.extend([("trigger", trigger.to_string()), ("error", message)]);
                self.log.error("turn_error", &fields);
            }
            let mut fields = turn.log_ids();
            fields.extend([
                ("trigger", trigger.to_string()),
                ("status", status.to_string()),
                ("duration_ms", elapsed.as_millis().to_string()),
            ]);
            fields.extend(turn.log_totals());
            self.log.info("turn_finished", &fields);
            run_result
        })
    }

    /// Publishes the waiting approval, then waits for the decision route, the
    /// turn's cancellation, or [`APPROVAL_TIMEOUT`]. The turn stays `running`.
    /// Every outcome but cancellation is recorded as an `approval_decided`
    /// frame; a timeout is a deny.
    pub(super) async fn wait_for_approval(
        &self,
        session: &OpenSession,
        turn: &Turn,
        cancel: &CancellationToken,
        request: ApprovalRequest,
    ) -> ApprovalDecision {
        loop {
            let mut actionable = None;
            match session.ctrl.resolve_shared_approval(&request, cancel).await {
                SharedApproval::Absent => {}
                SharedApproval::Decided(decision) => return decision,
                SharedApproval::AwaitingHuman(shared) => actionable = Some(shared),
            }
            let (decide, decided) = tokio::sync::oneshot::channel();
            let mut event = WireEvent::approval_requested(
                &request.approval_id,
                &request.tool_call_id,
                &request.command,
                &request.justification,
            );
            event.read_path = request.read_path.clone();
            event.approval = actionable.clone();
            session.lock().waiting = Some(WaitingApproval {
                id: request.approval_id.clone(),
                shared_revision: event.approval.as_ref().map(|request| request.revision),
                decide,
            });
            turn.push_event(event);
            self.bump_status();

            let (decision, label, refresh) = tokio::select! {
                biased;
                received = decided => match received {
                    Ok(ApprovalDecision::Allow) => (ApprovalDecision::Allow, "allow", false),
                    _ => (ApprovalDecision::Deny, "deny", false),
                },
                () = cancel.cancelled() => (ApprovalDecision::Cancelled, "", false),
                shared = async {
                    let scope = session.ctrl.approval_scope();
                    if let Ok(shared) = session.ctrl.approval_service().get(&request.approval_id,&scope.workspace,Some(&scope.session_id)) {
                        session.ctrl.approval_service().wait(&shared.id,&shared.scope,cancel).await.ok()
                    } else { std::future::pending().await }
                } => match shared {
                    Some(r) if r.state == otto_core::approval::State::Approved => (ApprovalDecision::Allow,"allow", false),
                    _ => (ApprovalDecision::Deny,"deny", false),
                },
                () = async {
                    let Some(binding) = &actionable else { return std::future::pending().await; };
                    let service = session.ctrl.approval_service();
                    let mut changes = service.changes();
                    let mut poll = tokio::time::interval(Duration::from_millis(200));
                    loop {
                        if let Ok(current) = service.get(&binding.id, &binding.scope.workspace, Some(&binding.scope.session_id))
                            && current.state == otto_core::approval::State::Pending
                            && (current.revision != binding.revision || current.subject != binding.subject) {
                            return;
                        }
                        tokio::select! { _ = changes.changed() => {}, _ = poll.tick() => {} }
                    }
                } => (ApprovalDecision::Deny, "superseded", true),
                () = session.ctrl.approval_withdrawn(&request.approval_id) => (ApprovalDecision::Deny, "deny", false),
                () = tokio::time::sleep(APPROVAL_TIMEOUT) => (ApprovalDecision::Deny, "timeout", false),
            };
            {
                let mut state = session.lock();
                if state
                    .waiting
                    .as_ref()
                    .is_some_and(|waiting| waiting.id == request.approval_id)
                {
                    state.waiting = None;
                }
                if !refresh {
                    state.remember_decided(&request.approval_id);
                }
            }
            if decision != ApprovalDecision::Cancelled {
                turn.push_event(WireEvent::approval_decided(&request.approval_id, label));
            }
            self.bump_status();
            if !refresh {
                return decision;
            }
        }
    }

    /// Starts a user turn on `session`, or queues it when `queue` is set and
    /// the session is busy. A wake turn needs no HTTP reply, so the scheduler
    /// runs it through [`ServeHost::run_wake`].
    /// Starts or queues a user turn. A turn whose `input_id` this session
    /// started recently is returned again instead of starting a second one;
    /// one whose `input_id` the transcript already holds fails with
    /// [`DUPLICATE_INPUT`].
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(super) fn start_turn(
        self: &Arc<Self>,
        session: &Arc<OpenSession>,
        text: String,
        image: Option<Block>,
        (channel, origin): (Option<Channel>, Option<otto_session::origin::Origin>),
        queue: bool,
        request_id: &str,
        input_id: Option<String>,
    ) -> Result<Arc<Turn>, String> {
        self.start_turn_with_provenance(
            session,
            text,
            image.into_iter().collect(),
            (channel, origin),
            queue,
            request_id,
            input_id,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_turn_with_provenance(
        self: &Arc<Self>,
        session: &Arc<OpenSession>,
        text: String,
        images: Vec<Block>,
        (channel, origin): (Option<Channel>, Option<otto_session::origin::Origin>),
        queue: bool,
        request_id: &str,
        input_id: Option<String>,
        input_provenance: Option<otto_core::model::InputProvenance>,
    ) -> Result<Arc<Turn>, String> {
        let id = new_id()?;
        let turn = if queue {
            // Only legacy /turns can queue, with at most one attachment.
            if images.len() > 1 {
                return Err("multi-image turns cannot be queued".into());
            }
            // The saved copy needs an input id so a restore can tell whether
            // the turn already started.
            let key = input_id.clone().unwrap_or_else(|| format!("queued:{id}"));
            let turn = self.build_turn(
                session,
                id.clone(),
                TRIGGER_USER,
                request_id,
                Some(key.clone()),
            );
            let request = QueueRequest {
                key,
                input_id,
                turn_id: Some(id),
                text,
                image: images.into_iter().next(),
                channel,
                origin,
                input_provenance,
                handle: Arc::clone(&turn),
            };
            let admitted = {
                let state = session.lock();
                if state.is_closing() {
                    return Err(TURN_ACTIVE.to_string());
                }
                // `enqueue` calls the host only for `changed`, which does not
                // take the session lock.
                session.scheduler().enqueue(request)
            };
            if let Err(error) = admitted {
                return admission_error(error);
            }
            turn
        } else {
            let turn = self.build_turn(session, id, TRIGGER_USER, request_id, None);
            let claim = {
                let mut state = session.lock();
                if state.is_closing() {
                    return Err(TURN_ACTIVE.to_string());
                }
                let claimed = session.scheduler().claim(ClaimRequest {
                    kind: ClaimKind::Turn,
                    key: None,
                    input_id: input_id.clone(),
                    handle: Some(Arc::clone(&turn)),
                });
                match claimed {
                    Ok(claim) => {
                        turn.start_running(session.ctrl.history().len());
                        state.set_last_turn(Arc::clone(&turn));
                        claim
                    }
                    Err(error) => return admission_error(error),
                }
            };
            let input = UserInput {
                text,
                images,
                channel,
                origin,
                input_id,
                provenance: input_provenance,
            };
            self.announce_user_turn(&turn, &input);
            self.spawn_claimed_turn(session, &turn, claim, input);
            turn
        };
        session.touch();
        self.bump_status();
        Ok(turn)
    }

    /// Runs `turn` in its own task, holding `claim` until it ends.
    fn spawn_claimed_turn(
        self: &Arc<Self>,
        session: &Arc<OpenSession>,
        turn: &Arc<Turn>,
        claim: Claim<ServeHost>,
        input: UserInput,
    ) {
        let (server, session, turn) = (Arc::clone(self), Arc::clone(session), Arc::clone(turn));
        tokio::spawn(async move {
            session.ctrl.set_next_input_id(input.input_id.clone());
            session.ctrl.set_next_input_provenance(input.provenance);
            let cancel = claim.cancel_token().clone();
            server.run_user_turn(&session, &turn, input, &cancel).await;
            // A turn that ran for longer than the idle timeout restarts the
            // clock, so a reader can still replay it from the buffer.
            session.touch();
            // Releasing the claim makes the scheduler start what waits and
            // check for notifications that came too late for this turn.
            drop(claim);
        });
    }
}
