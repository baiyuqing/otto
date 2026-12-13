//! Dispatcher: request routing and prompt task start.

use super::*;

impl Dispatcher {
    pub(super) fn handle_line(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let frame: Value = match serde_json::from_str(line) {
            Ok(frame) => frame,
            Err(failure) => {
                return self
                    .connection
                    .reply(Value::Null, Err(error(PARSE_ERROR, failure.to_string())));
            }
        };
        let Some(object) = frame.as_object() else {
            return self.connection.reply(
                Value::Null,
                Err(error(INVALID_REQUEST, "frame is not a JSON object")),
            );
        };
        let method = object.get("method").and_then(Value::as_str);
        let id = object.get("id").cloned();
        match (method, id) {
            (Some(method), Some(id)) => {
                let params = object.get("params").cloned().unwrap_or(Value::Null);
                self.request(method.to_string(), id, params);
            }
            (Some("session/cancel"), None) => {
                let session_id = object
                    .get("params")
                    .and_then(|params| params.get("sessionId"))
                    .and_then(Value::as_str);
                if let Some(session_id) = session_id {
                    self.connection.cancel_session(session_id);
                }
            }
            (Some(_), None) => {}
            (None, Some(_)) if object.contains_key("result") || object.contains_key("error") => {
                self.connection.client_response(frame);
            }
            _ => self.connection.reply(
                object.get("id").cloned().unwrap_or(Value::Null),
                Err(error(
                    INVALID_REQUEST,
                    "not a request, notification or response",
                )),
            ),
        }
    }

    pub(super) fn request(&mut self, method: String, id: Value, params: Value) {
        let connection = Arc::clone(&self.connection);
        match method.as_str() {
            "initialize" => {
                let platforms = schedule::delivery_platforms(&params);
                if let Err(message) = schedule::delivery_chats(&params, &platforms) {
                    return connection.reply(id, Err(invalid_params(message)));
                }
                *connection
                    .client_capabilities
                    .lock()
                    .expect("ACP capabilities") = params.clone();
                if !self.scheduling
                    && let Some(worker) = schedule::worker(&connection, platforms)
                {
                    self.scheduling = true;
                    let stop = self.stop.clone();
                    self.tasks.spawn(worker.run(stop));
                }
                connection.reply(id, initialize_result());
            }
            "session/new" => {
                self.tasks.spawn(async move {
                    let reply = connection.new_session(params).await;
                    connection.reply(id, reply.clone());
                    connection.advertise_commands(&reply);
                    connection.notices_ready(&reply);
                });
            }
            "session/load" => {
                self.tasks.spawn(async move {
                    let reply = connection.load_session(params).await;
                    connection.reply(id, reply.clone());
                    connection.advertise_commands(&reply);
                    connection.notices_ready(&reply);
                });
            }
            "session/list" => {
                self.tasks.spawn(async move {
                    let reply = connection.list_sessions(params).await;
                    connection.reply(id, reply);
                });
            }
            "session/prompt" => self.start_prompt(id, &params),
            "_otto/tasks/steer" => {
                self.tasks.spawn(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase", deny_unknown_fields)]
                    struct Input {
                        session_id: String,
                        text: String,
                    }
                    let reply = match serde_json::from_value::<Input>(params) {
                        Err(failure) => Err(invalid_params(failure.to_string())),
                        Ok(input) if input.text.trim().is_empty() => Err(invalid_params(
                            "text must contain non-whitespace characters",
                        )),
                        Ok(input) if input.text.len() > 32_000 => {
                            Err(invalid_params("text must be at most 32000 UTF-8 bytes"))
                        }
                        Ok(input) => match &connection.backend {
                            Backend::Local(local) => match local.session(&input.session_id) {
                                None => Err(unknown_session()),
                                Some(session) => session
                                    .controller
                                    .steer(&input.text)
                                    .map(|message| {
                                        serde_json::to_value(message)
                                            .expect("steering message serializes")
                                    })
                                    .map_err(|failure| error(INTERNAL_ERROR, failure)),
                            },
                            Backend::Attach(relay) => relay
                                .client
                                .steer(&input.session_id, &input.text)
                                .await
                                .map(|message| {
                                    serde_json::to_value(message)
                                        .expect("steering message serializes")
                                })
                                .map_err(|failure| relay.task_control_error(failure)),
                        },
                    };
                    connection.reply(id, reply);
                });
            }
            "_otto/tasks/control" => {
                self.tasks.spawn(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase", deny_unknown_fields)]
                    struct Input {
                        session_id: String,
                        text: String,
                        #[serde(default)]
                        input_id: Option<String>,
                        #[serde(default)]
                        channel: Option<Channel>,
                    }
                    let reply = match serde_json::from_value::<Input>(params) {
                        Err(failure) => Err(invalid_params(failure.to_string())),
                        Ok(input) if input.text.trim().is_empty() => Err(invalid_params(
                            "text must contain non-whitespace characters",
                        )),
                        Ok(input) if input.text.len() > 32_000 => {
                            Err(invalid_params("text must be at most 32000 UTF-8 bytes"))
                        }
                        Ok(input) => {
                            connection
                                .control_message(
                                    &input.session_id,
                                    &input.text,
                                    input.channel,
                                    input.input_id.as_deref(),
                                )
                                .await
                        }
                    };
                    connection.reply(id, reply);
                });
            }
            "_otto/approvals/message" => {
                self.tasks.spawn(async move {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase", deny_unknown_fields)]
                    struct Input {
                        session_id: String,
                        text: String,
                        #[serde(default)]
                        input_id: Option<String>,
                        #[serde(default)]
                        channel: Option<Channel>,
                    }
                    let reply = match serde_json::from_value::<Input>(params) {
                        Err(failure) => Err(invalid_params(failure.to_string())),
                        Ok(input) => match &connection.backend {
                            Backend::Local(local) => match local.session(&input.session_id) {
                                None => Err(unknown_session()),
                                Some(session) => {
                                    let cancel = session.turn.token();
                                    match session
                                        .controller
                                        .approval_message_with_provenance(
                                            &input.text,
                                            input.channel,
                                            input.input_id.as_deref(),
                                            Some(connection.input_provenance()),
                                            &cancel,
                                        )
                                        .await
                                    {
                                        Ok(reply) => result(reply),
                                        Err(failure) => Err(error(INTERNAL_ERROR, failure)),
                                    }
                                }
                            },
                            Backend::Attach(relay) => match connection
                                .input_client(&relay.client)
                                .approval_message_with_identity(
                                    &input.session_id,
                                    &input.text,
                                    input.channel,
                                    input.input_id.as_deref(),
                                )
                                .await
                            {
                                Ok(reply) => result(reply),
                                Err(failure) => Err(error(INTERNAL_ERROR, failure.to_string())),
                            },
                        },
                    };
                    connection.reply(id, reply);
                });
            }
            "_otto/approval_policy/get" | "_otto/approval_policy/set" => {
                self.tasks.spawn(async move {
                    let reply = connection.approval_policy(&method, params).await;
                    connection.reply(id, reply);
                });
            }
            "_otto/approval_mode/get" | "_otto/approval_mode/set" => {
                self.tasks.spawn(async move {
                    let reply = connection.approval_mode(&method, params).await;
                    connection.reply(id, reply);
                });
            }
            "_otto/approvals/list"
            | "_otto/approvals/watch"
            | "_otto/approvals/get"
            | "_otto/approvals/decide"
            | "_otto/approvals/withdraw" => {
                self.tasks.spawn(async move {
                    let reply = connection.shared_approval(&method, params).await;
                    connection.reply(id, reply);
                });
            }
            _ => connection.reply(
                id,
                Err(error(METHOD_NOT_FOUND, format!("unknown method {method}"))),
            ),
        }
    }

    /// Validates the request and installs the prompt token here, in the read
    /// loop, so a `session/cancel` read next already finds it.
    pub(super) fn start_prompt(&mut self, id: Value, params: &Value) {
        let connection = Arc::clone(&self.connection);
        let (session_id, text, channel) = match parse_prompt(params) {
            Ok(parsed) => parsed,
            Err(failure) => return connection.reply(id, Err(failure)),
        };
        let origin = parse_origin(params, channel);
        let request_id = parse_request_id(params);
        let input_id = match parse_input_id(params) {
            Ok(input_id) => input_id,
            Err(failure) => return connection.reply(id, Err(failure)),
        };
        let Some(target) = connection.target(&session_id) else {
            return connection.reply(id, Err(unknown_session()));
        };
        match command::parse(&text) {
            Some(command::Command::Steer { guidance }) => {
                let guidance = guidance.to_string();
                self.tasks.spawn(async move {
                    let reply = connection.steer_prompt(&session_id, &guidance).await;
                    connection.reply(id, reply);
                });
                return;
            }
            Some(command::Command::Queue { prompt }) => {
                if prompt.trim().is_empty() {
                    return connection.reply(
                        id,
                        Err(invalid_params("/queue requires a non-empty prompt")),
                    );
                }
                if prompt.len() > 32_000 {
                    return connection.reply(
                        id,
                        Err(invalid_params(
                            "/queue prompt must be at most 32000 UTF-8 bytes",
                        )),
                    );
                }
                let prompt = prompt.to_string();
                match target {
                    Target::Local(session) => {
                        let reply = connection.queue_local(
                            &session,
                            &session_id,
                            prompt,
                            (channel, origin),
                            input_id,
                        );
                        if reply.is_ok() {
                            connection.say(
                                &session_id,
                                "Follow-up accepted; its answer will arrive as a later session update.",
                            );
                        }
                        connection.reply(id, reply);
                    }
                    Target::Attach(slot) => {
                        let Ok((followup_id, token)) = slot.begin_followup(&self.stop) else {
                            return connection.reply(
                                id,
                                Err(error(INTERNAL_ERROR, "queue is full (16 pending prompts)")),
                            );
                        };
                        self.tasks.spawn(async move {
                            let Backend::Attach(relay) = &connection.backend else {
                                unreachable!("backend remains attach for this request")
                            };
                            slot.wait_followup_admission(followup_id).await;
                            if token.is_cancelled() {
                                slot.finish_followup_admission(followup_id);
                                connection.say(&session_id, "Queued follow-up canceled before it started.");
                                connection.reply(
                                    id,
                                    result(PromptResponse::new(StopReason::EndTurn)),
                                );
                                slot.end_followup(followup_id);
                                return;
                            }
                            let started = relay
                                .start_queued_prompt(
                                    &connection,
                                    &session_id,
                                    &prompt,
                                    channel,
                                    origin.as_ref(),
                                    (request_id.as_deref(), input_id.as_deref()),
                                )
                                .await;
                            match started {
                                Ok(stream) => {
                                    connection.say(
                                        &session_id,
                                        "Follow-up accepted; its answer will arrive as a later session update.",
                                    );
                                    connection.reply(
                                        id,
                                        result(PromptResponse::new(StopReason::EndTurn)),
                                    );
                                    slot.finish_followup_admission(followup_id);
                                    let reply = relay
                                        .stream_turn(&connection, &session_id, stream, &token)
                                        .await;
                                    if let Some(notice) = queued_outcome_notice(&reply) {
                                        connection.say(&session_id, &notice);
                                    }
                                }
                                Err(failure) => {
                                    connection.reply(id, Err(failure));
                                    slot.finish_followup_admission(followup_id);
                                }
                            }
                            slot.end_followup(followup_id);
                        });
                    }
                }
                return;
            }
            _ => {}
        }
        match target {
            Target::Local(session) => {
                // Registered here, before the task is spawned, so a
                // `session/cancel` read next reaches this prompt even while
                // it waits for the scheduler.
                let waiting = session.turn.wait(&self.stop);
                self.tasks.spawn(async move {
                    let reply = connection
                        .local_session_prompt(
                            &session,
                            &session_id,
                            (text, channel, origin),
                            (request_id.as_deref(), input_id),
                            waiting,
                        )
                        .await;
                    connection.reply(id, reply);
                });
            }
            Target::Attach(slot) => self.start_attached_prompt(
                id,
                slot,
                (session_id, text, channel, origin),
                (request_id, input_id),
            ),
        }
    }

    /// An attached prompt claims the slot here, before its task is spawned,
    /// so a `session/cancel` read next finds the token. When the slot is busy
    /// the task claims it again before it answers. A slash command that finds
    /// the slot busy waits for it instead (`PromptSlot::enqueue_command`).
    fn start_attached_prompt(
        &mut self,
        id: Value,
        slot: Arc<PromptSlot>,
        (session_id, text, channel, origin): (String, String, Option<Channel>, Option<Origin>),
        (request_id, input_id): (Option<String>, Option<String>),
    ) {
        let connection = Arc::clone(&self.connection);
        let stop = self.stop.clone();
        let early_token = slot.begin(&stop);
        let holds_slot = early_token.is_some();
        let is_command = command::is_command(&text);
        // A command that finds the slot busy waits for this connection's own
        // prompt and follow-ups, in arrival order. It is registered here so a
        // `session/cancel` read next reaches it.
        let waiter = if is_command && early_token.is_none() {
            match slot.enqueue_command(&stop) {
                Ok(waiter) => Some(waiter),
                Err(message) => {
                    return connection.reply(id, Err(error(INTERNAL_ERROR, message)));
                }
            }
        } else {
            None
        };
        self.tasks.spawn(async move {
            // A slash command is never guidance for the running task.
            if !is_command {
                match connection
                    .admit_prompt(&session_id, &text, input_id.as_deref())
                    .await
                {
                    Ok(ActiveInputAdmission::Steered) => {
                        if holds_slot {
                            slot.end();
                        }
                        connection.say(
                            &session_id,
                            "Guidance accepted for the active task; it will be delivered at the next safe boundary.",
                        );
                        connection.reply(id, result(PromptResponse::new(StopReason::EndTurn)));
                        return;
                    }
                    Ok(ActiveInputAdmission::ApprovalPending) => {
                        if holds_slot {
                            slot.end();
                        }
                        connection.say(
                            &session_id,
                            "The active task is waiting for approval; resolve that approval before sending task guidance.",
                        );
                        connection.reply(id, result(PromptResponse::new(StopReason::EndTurn)));
                        return;
                    }
                    Ok(ActiveInputAdmission::Idle) => {}
                    Err(failure) => {
                        if holds_slot {
                            slot.end();
                        }
                        connection.reply(id, Err(failure));
                        return;
                    }
                }
            }

            let token = if let Some(waiter) = waiter {
                match waiter.acquire().await {
                    Some(token) => token,
                    None => {
                        return connection
                            .reply(id, result(PromptResponse::new(StopReason::Cancelled)));
                    }
                }
            } else {
                let Some(token) = early_token.or_else(|| slot.begin(&stop)) else {
                    return connection.reply(
                        id,
                        Err(error(INTERNAL_ERROR, "a prompt is already running")),
                    );
                };
                token
            };
            let reply = connection
                .prompt(
                    &session_id,
                    text,
                    channel,
                    origin,
                    (request_id.as_deref(), input_id.as_deref()),
                    &token,
                )
                .await;
            slot.end();
            connection.reply(id, reply);
        });
    }
}
