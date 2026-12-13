//! Connection prompt, steering, command and local prompt turns.

use super::*;

impl Connection {
    /// Runs one normal prompt to its stop reason. Local slash commands run
    /// here and never reach the task model.
    pub(super) async fn prompt(
        &self,
        session_id: &str,
        text: String,
        channel: Option<Channel>,
        origin: Option<Origin>,
        (request_id, input_id): (Option<&str>, Option<&str>),
        cancel: &CancellationToken,
    ) -> Reply {
        if let Some(command) = command::parse(&text) {
            return self.run_command(session_id, command, cancel).await;
        }
        // Keep the local agent turn and attach transport state machines on the
        // heap. Combining both large futures inline can overflow the default
        // ACP task stack as either backend evolves.
        match &self.backend {
            Backend::Local(local) => {
                let session = local.session(session_id).ok_or_else(unknown_session)?;
                if let Some(input_id) = input_id {
                    if session.controller.has_input(input_id) {
                        return Err(invalid_params(otto_assembly::task_control::DUPLICATE_INPUT));
                    }
                    session
                        .controller
                        .set_next_input_id(Some(input_id.to_string()));
                }
                session
                    .controller
                    .set_next_input_provenance(Some(self.input_provenance()));
                let reply = Box::pin(self.local_prompt(
                    local,
                    &session,
                    session_id,
                    text,
                    (channel, origin),
                    cancel,
                ))
                .await;
                session.controller.set_next_input_id(None);
                reply
            }
            Backend::Attach(relay) => {
                Box::pin(relay.prompt(
                    self,
                    session_id,
                    &text,
                    (channel, origin.as_ref()),
                    (request_id, input_id),
                    cancel,
                ))
                .await
            }
        }
    }

    /// Runs one `session/prompt` of a local session. Guidance for the active
    /// task is admitted first, except for a slash command. Otherwise the
    /// prompt waits until the scheduler has no running turn and no waiting
    /// prompt, then runs under a claim.
    pub(super) async fn local_session_prompt(
        self: &Arc<Self>,
        session: &Session,
        session_id: &str,
        (text, channel, origin): (String, Option<Channel>, Option<Origin>),
        (request_id, input_id): (Option<&str>, Option<String>),
        waiting: local_host::WaitingPrompt,
    ) -> Reply {
        let end_turn = || result(PromptResponse::new(StopReason::EndTurn));
        // A slash command is never guidance: it waits below like an ordinary
        // prompt and `prompt` runs it once the scheduler grants the claim.
        if !command::is_command(&text) {
            match self
                .admit_prompt(session_id, &text, input_id.as_deref())
                .await?
            {
                ActiveInputAdmission::Steered => {
                    self.say(
                        session_id,
                        "Guidance accepted for the active task; it will be delivered at the next safe boundary.",
                    );
                    return end_turn();
                }
                ActiveInputAdmission::ApprovalPending => {
                    self.say(
                        session_id,
                        "The active task is waiting for approval; resolve that approval before sending task guidance.",
                    );
                    return end_turn();
                }
                ActiveInputAdmission::Idle => {}
            }
        }
        let cancelled = || result(PromptResponse::new(StopReason::Cancelled));
        let scheduler = self.scheduler(session, session_id);
        let request = ClaimRequest {
            kind: ClaimKind::Turn,
            key: None,
            input_id: input_id.clone(),
            handle: Some(()),
        };
        let claim = match scheduler.claim_when_idle(request, waiting.token()).await {
            Ok(claim) => claim,
            Err(ScheduleError::Cancelled | ScheduleError::Closed) => return cancelled(),
            Err(ScheduleError::Delivered | ScheduleError::Tracked(())) => {
                return Err(invalid_params(otto_assembly::task_control::DUPLICATE_INPUT));
            }
            Err(other) => return Err(error(INTERNAL_ERROR, other.to_string())),
        };
        // `session/cancel` cancels the waiting token before it cancels the
        // scheduler's claim, so a cancel that fell between the two is seen here.
        if waiting.token().is_cancelled() {
            return cancelled();
        }
        drop(waiting);
        let _running = session.turn.enter(claim.cancel_token().clone());
        self.prompt(
            session_id,
            text,
            channel,
            origin,
            (request_id, input_id.as_deref()),
            claim.cancel_token(),
        )
        .await
    }

    /// `/queue` on a local session: the scheduler starts the prompt at once
    /// when nothing runs or waits and otherwise saves it in the turn queue
    /// journal and queues it. A repeated input id is accepted again.
    pub(super) fn queue_local(
        self: &Arc<Self>,
        session: &Session,
        session_id: &str,
        prompt: String,
        (channel, origin): (Option<Channel>, Option<Origin>),
        input_id: Option<String>,
    ) -> Reply {
        let scheduler = self.scheduler(session, session_id);
        let key = input_id.clone().unwrap_or_else(|| {
            format!("queued:{}", otto_assembly::sidecar_mailbox::new_input_id())
        });
        let request = QueueRequest {
            key,
            input_id,
            turn_id: None,
            text: prompt,
            image: None,
            channel,
            origin,
            input_provenance: Some(self.queued_input_provenance()),
            handle: (),
        };
        match scheduler.enqueue(request) {
            Ok(_) | Err(ScheduleError::Tracked(())) => {
                result(PromptResponse::new(StopReason::EndTurn))
            }
            Err(ScheduleError::QueueFull) => {
                Err(error(INTERNAL_ERROR, "queue is full (16 pending prompts)"))
            }
            Err(ScheduleError::Delivered) => {
                Err(invalid_params(otto_assembly::task_control::DUPLICATE_INPUT))
            }
            Err(failure @ ScheduleError::CommitUnknown(())) => Err(error(
                INTERNAL_ERROR,
                format!("{failure}; the prompt is queued in this session and may still run"),
            )),
            Err(other) => Err(error(INTERNAL_ERROR, other.to_string())),
        }
    }

    /// Runs a queued prompt as normal user text; slash commands inside its
    /// payload are not recursively interpreted as ACP control commands.
    pub(super) async fn queued_prompt(
        &self,
        session_id: &str,
        text: String,
        channel: Option<Channel>,
        origin: Option<Origin>,
        request_id: Option<&str>,
        cancel: &CancellationToken,
    ) -> Reply {
        // Match `prompt`: queued turns use the same backend boundary and must
        // not inline either large state machine into this dispatcher.
        match &self.backend {
            Backend::Local(local) => {
                let session = local.session(session_id).ok_or_else(unknown_session)?;
                Box::pin(self.local_prompt(
                    local,
                    &session,
                    session_id,
                    text,
                    (channel, origin),
                    cancel,
                ))
                .await
            }
            Backend::Attach(relay) => {
                Box::pin(relay.prompt(
                    self,
                    session_id,
                    &text,
                    (channel, origin.as_ref()),
                    (request_id, None),
                    cancel,
                ))
                .await
            }
        }
    }

    /// Deterministically admits an ordinary prompt to the exact active run.
    /// It intentionally does not use the model-backed control dialogue.
    pub(super) async fn admit_prompt(
        &self,
        session_id: &str,
        text: &str,
        input_id: Option<&str>,
    ) -> Result<ActiveInputAdmission, agent_client_protocol_schema::v1::Error> {
        match &self.backend {
            Backend::Local(local) => local
                .session(session_id)
                .ok_or_else(unknown_session)?
                .controller
                .admit_active_input_with_provenance(text, input_id, Some(self.input_provenance()))
                .map_err(|message| error(INTERNAL_ERROR, message)),
            Backend::Attach(relay) => self
                .input_client(&relay.client)
                .admit_input(session_id, text, input_id)
                .await
                .map_err(|failure| relay.task_control_error(failure)),
        }
    }

    pub(super) async fn steer_prompt(&self, session_id: &str, guidance: &str) -> Reply {
        let accepted = match &self.backend {
            Backend::Local(local) => match local.session(session_id) {
                Some(session) => session
                    .controller
                    .steer_input_with_provenance(guidance, None, Some(self.input_provenance()))
                    .map_err(|message| error(INTERNAL_ERROR, message)),
                None => return Err(unknown_session()),
            },
            Backend::Attach(relay) => self
                .input_client(&relay.client)
                .steer(session_id, guidance)
                .await
                .map_err(|failure| relay.task_control_error(failure))
                .and_then(|message| {
                    (message.status == otto_agent::steering::Status::Queued)
                        .then_some(message)
                        .ok_or_else(|| {
                            error(INTERNAL_ERROR, "the active task did not accept guidance")
                        })
                }),
        };
        match accepted {
            Ok(message) => {
                self.say(
                    session_id,
                    &format!(
                        "Guidance queued (#{}): {}\nIt will be delivered at the next safe boundary.",
                        message.id, message.text
                    ),
                );
                result(PromptResponse::new(StopReason::EndTurn))
            }
            Err(failure) => Err(failure),
        }
    }

    pub(super) async fn control_message(
        &self,
        session_id: &str,
        text: &str,
        channel: Option<Channel>,
        input_id: Option<&str>,
    ) -> Reply {
        let reply = match &self.backend {
            Backend::Local(local) => match local.session(session_id) {
                Some(session) => {
                    let cancel = session.turn.token();
                    session
                        .controller
                        .control_message_with_provenance(
                            text,
                            channel,
                            input_id,
                            Some(self.input_provenance()),
                            &cancel,
                        )
                        .await
                        .map_err(|message| error(INTERNAL_ERROR, message))?
                }
                None => return Err(unknown_session()),
            },
            Backend::Attach(relay) => self
                .input_client(&relay.client)
                .control_message_with_identity(session_id, text, channel, input_id)
                .await
                .map_err(|failure| relay.task_control_error(failure))?,
        };
        result(reply)
    }

    pub(super) async fn run_command(
        &self,
        session_id: &str,
        command: command::Command<'_>,
        cancel: &CancellationToken,
    ) -> Reply {
        let end_turn = || result(PromptResponse::new(StopReason::EndTurn));
        match (&self.backend, command) {
            (Backend::Local(local), command) => {
                let session = local.session(session_id).ok_or_else(unknown_session)?;
                match command {
                    command::Command::Remember { args } => {
                        let controller = session.controller.clone();
                        let args = args.to_owned();
                        tokio::task::spawn_blocking(move || {
                            controller.memory_command("remember", &args)
                        })
                        .await
                        .map_err(|error| super::error(INTERNAL_ERROR, error.to_string()))?
                        .map_err(|error| super::error(INTERNAL_ERROR, error.message))?;
                        self.local_command_receipts(
                            session_id,
                            &session.controller.info().local_commands,
                        );
                        end_turn()
                    }
                    command::Command::Permissions { args } => {
                        let text = session
                            .controller
                            .permissions_command(args)
                            .map_err(|e| invalid_params(&e))?;
                        self.say(session_id, &text);
                        end_turn()
                    }
                    command::Command::Model { selector } => {
                        if selector.is_empty() {
                            let info = session.controller.info();
                            let available = session.controller.models();
                            self.say(
                                session_id,
                                &command::model_text(
                                    &info.model_selector,
                                    &info.provider_type,
                                    &info.thinking,
                                    &available,
                                ),
                            );
                            return end_turn();
                        }
                        if !selector.contains('/') {
                            return Err(invalid_params(command::bare_model_hint(selector)));
                        }
                        match session.controller.switch_model_result(selector).await {
                            Ok(switched) => {
                                let info = session.controller.info();
                                self.say(
                                    session_id,
                                    &command::model_switched_text(
                                        &info.model_selector,
                                        &info.provider_type,
                                    ),
                                );
                                for warning in switched.warnings {
                                    self.say(session_id, &local.redact(&warning));
                                }
                                end_turn()
                            }
                            Err(message) => Err(invalid_params(local.redact(&message))),
                        }
                    }
                    command::Command::Context => {
                        // The report reads the session file for `not_in_request`.
                        let controller = session.controller.clone();
                        let report =
                            tokio::task::spawn_blocking(move || controller.context_report())
                                .await
                                .ok()
                                .flatten();
                        self.say(
                            session_id,
                            &report.map_or(command::CONTEXT_UNAVAILABLE.to_string(), |report| {
                                command::context_text(&report)
                            }),
                        );
                        end_turn()
                    }
                    command::Command::Compact { focus } => {
                        let outcome = session
                            .controller
                            .compact(
                                focus,
                                &mut |event| {
                                    if let Some(update) =
                                        update::event_update(&update::local_wire(&event))
                                    {
                                        self.update(session_id, update);
                                    }
                                },
                                cancel,
                            )
                            .await;
                        match outcome {
                            Ok(done) => {
                                self.say(
                                    session_id,
                                    &command::compaction_text(&to_wire_compaction(&done)),
                                );
                                end_turn()
                            }
                            Err(_) if cancel.is_cancelled() => {
                                result(PromptResponse::new(StopReason::Cancelled))
                            }
                            Err(failure) => {
                                Err(error(INTERNAL_ERROR, local.redact(&failure.to_string())))
                            }
                        }
                    }
                    command::Command::Steer { guidance } => {
                        match session.controller.steer(guidance) {
                            Ok(message) => {
                                self.say(
                                    session_id,
                                    &format!(
                                        "Guidance queued (#{}): {}\nIt will be delivered at the next safe boundary.",
                                        message.id, message.text
                                    ),
                                );
                                end_turn()
                            }
                            Err(message) => Err(error(INTERNAL_ERROR, message)),
                        }
                    }
                    command::Command::Queue { .. } => Err(invalid_params(
                        "nested /queue is not supported; submit a top-level /queue prompt",
                    )),
                }
            }
            (Backend::Attach(relay), command::Command::Remember { args }) => {
                relay
                    .client
                    .memory_command(session_id, "remember", args)
                    .await
                    .map_err(|error| super::error(INTERNAL_ERROR, error.to_string()))?;
                let info = relay
                    .client
                    .session(session_id)
                    .await
                    .map_err(|error| super::error(INTERNAL_ERROR, error.to_string()))?;
                self.local_command_receipts(session_id, &info.local_commands);
                end_turn()
            }
            (Backend::Attach(relay), command) => {
                let text = relay.run_command(command, session_id, cancel).await?;
                match text {
                    Some(text) => {
                        self.say(session_id, &text);
                        end_turn()
                    }
                    None => result(PromptResponse::new(StopReason::Cancelled)),
                }
            }
        }
    }

    /// Runs one local prompt, including the approval retries.
    pub(super) async fn local_prompt(
        &self,
        local: &Local,
        session: &Session,
        session_id: &str,
        text: String,
        (channel, origin): (Option<Channel>, Option<Origin>),
        cancel: &CancellationToken,
    ) -> Reply {
        let outcome = session
            .controller
            .run_with_channel(
                Step::Text(&text),
                channel,
                origin,
                &mut |event| {
                    if let Some(update) = update::event_update(&update::local_wire(&event)) {
                        self.update(session_id, update);
                    }
                },
                cancel,
                |request| async move {
                    match session
                        .controller
                        .resolve_shared_approval(&request, cancel)
                        .await
                    {
                        SharedApproval::Absent => {}
                        SharedApproval::Decided(decision) => return decision,
                        SharedApproval::AwaitingHuman(shared) => {
                            if shared.kind == otto_core::approval::Kind::Confirmation
                                || self
                                    .client_capabilities
                                    .lock()
                                    .expect("ACP capabilities")
                                    .pointer("/_meta/otto/approvals/version")
                                    .and_then(serde_json::Value::as_u64)
                                    == Some(1)
                            {
                                return self
                                    .confirmation(&session.controller, &shared, cancel)
                                    .await;
                            }
                            return approval::shared_request_permission(
                                self,
                                &session.controller,
                                &shared,
                                &request,
                                cancel,
                            )
                            .await;
                        }
                    }
                    request_permission(
                        self,
                        session_id,
                        &request.tool_call_id,
                        &request.command,
                        &request.read_path,
                        &request.justification,
                        cancel,
                    )
                    .await
                },
            )
            .await;
        match outcome {
            Ok(Stop::EndTurn) => result(PromptResponse::new(StopReason::EndTurn)),
            Ok(Stop::Cancelled) => result(PromptResponse::new(StopReason::Cancelled)),
            Err(failure) => Err(error(INTERNAL_ERROR, local.redact(&failure.to_string()))),
        }
    }
}
