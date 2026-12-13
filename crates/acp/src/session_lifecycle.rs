//! Connection session creation, restore, scheduler start and notice watcher start.

use super::*;

impl Connection {
    /// Where the prompts of a session this connection has opened go.
    pub(super) fn target(&self, id: &str) -> Option<Target> {
        match &self.backend {
            Backend::Local(local) => local.session(id).map(Target::Local),
            Backend::Attach(relay) => relay.slot(id).map(Target::Attach),
        }
    }

    /// The turn scheduler of a local session, opened on first use. It
    /// restores the prompts saved in the session's turn queue, runs them in
    /// order and runs wake turns when a notification is pending. `session/new`
    /// and `session/load` open it explicitly, `session/load` after the history
    /// replay, so a restored prompt cannot stream before the replay. A
    /// repeated `session/load` reuses it and does not restore again.
    pub(super) fn scheduler<'a>(
        self: &Arc<Self>,
        session: &'a Session,
        session_id: &str,
    ) -> &'a Arc<LocalScheduler> {
        session.scheduler.get_or_init(|| {
            let host = Arc::new(LocalHost {
                connection: Arc::downgrade(self),
                controller: Arc::clone(&session.controller),
                session_id: session_id.to_string(),
                turn: Arc::clone(&session.turn),
            });
            TurnScheduler::open(
                Arc::clone(&session.controller),
                host,
                self.task_stop.clone(),
            )
        })
    }

    pub(super) fn open_scheduler(self: &Arc<Self>, session_id: &str) {
        if let Backend::Local(local) = &self.backend
            && let Some(session) = local.session(session_id)
        {
            self.scheduler(&session, session_id);
        }
    }

    /// Closes every local session's scheduler and waits for its driver task.
    /// The journals keep their prompts for the next open.
    pub(super) async fn close_schedulers(&self) {
        let Backend::Local(local) = &self.backend else {
            return;
        };
        let schedulers: Vec<Arc<LocalScheduler>> = local
            .sessions
            .lock()
            .expect("session map")
            .values()
            .filter_map(|session| session.scheduler.get().cloned())
            .collect();
        for scheduler in &schedulers {
            scheduler.close();
        }
        for scheduler in &schedulers {
            scheduler.stopped().await;
        }
    }

    /// `session/cancel`: cancels the running turn and every prompt that waits.
    /// A local session also drops its queued prompts, journal first.
    pub(super) fn cancel_session(&self, session_id: &str) {
        match self.target(session_id) {
            Some(Target::Local(session)) => {
                // Before the scheduler, so a prompt that claims between the
                // two calls is cancelled by the scheduler's own token.
                session.turn.cancel_waiting();
                let Some(scheduler) = session.scheduler.get() else {
                    return;
                };
                match scheduler.cancel_all() {
                    Ok(0) => {}
                    Ok(dropped) => self.say(
                        session_id,
                        &format!("Canceled {dropped} queued follow-up prompt(s)."),
                    ),
                    Err(error) => self.say(
                        session_id,
                        if error.commit_unknown() {
                            "The active prompt was canceled, but queued-prompt cancellation has unknown durability; queued prompts remain pending."
                        } else {
                            "The active prompt was canceled, but queued prompts could not be durably canceled and remain pending."
                        },
                    ),
                }
            }
            Some(Target::Attach(slot)) => slot.cancel(),
            None => {}
        }
    }

    /// Local ACP stays pinned to its workspace; serve owns attach admission.
    pub(super) fn request_workspace(&self, cwd: Option<&str>) -> Result<PathBuf, Error> {
        let cwd = cwd.ok_or_else(|| invalid_params("cwd is required"))?;
        if !Path::new(cwd).is_absolute() {
            return Err(invalid_params("cwd must be an absolute path"));
        }
        if matches!(&self.backend, Backend::Attach(_)) {
            return Ok(PathBuf::from(cwd));
        }
        match otto_fs::canonical_directory(Path::new(cwd)) {
            Ok(canonical) if canonical == self.workspace => Ok(canonical),
            _ => Err(invalid_params(format!(
                "cwd must be the workspace {}",
                self.workspace.display()
            ))),
        }
    }

    pub(super) async fn new_session(self: &Arc<Self>, params: Value) -> Reply {
        let params = SessionParams::parse(params)?;
        let workspace = self.request_workspace(params.cwd.as_deref())?;
        params.check_mcp_servers()?;
        let reply = match &self.backend {
            Backend::Local(local) => local.new_session().await,
            Backend::Attach(relay) => relay.new_session(&workspace).await,
        }?;
        let id = reply
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        self.open_scheduler(id);
        self.start_notice_watcher(id).await;
        Ok(reply)
    }

    pub(super) async fn load_session(self: &Arc<Self>, params: Value) -> Reply {
        let params = SessionParams::parse(params)?;
        let workspace = self.request_workspace(params.cwd.as_deref())?;
        params.check_mcp_servers()?;
        let id = params.session_id.unwrap_or_default();
        if !is_session_id(&id) {
            return Err(invalid_params(
                "sessionId must be 32 lowercase hexadecimal characters",
            ));
        }
        let (history, plan) = match &self.backend {
            Backend::Local(local) => local.load_session(&id, &workspace).await?,
            Backend::Attach(relay) => relay.load_session(&id, &workspace).await?,
        };
        for update in update::history_updates(&history) {
            self.update(&id, update);
        }
        let receipts = match &self.backend {
            Backend::Local(local) => local
                .session(&id)
                .map(|session| session.controller.info().local_commands)
                .unwrap_or_default(),
            Backend::Attach(relay) => relay
                .client
                .session(&id)
                .await
                .map(|info| info.local_commands)
                .unwrap_or_default(),
        };
        self.local_command_receipts(&id, &receipts);
        if !plan.is_empty() {
            self.update(&id, update::plan_update(&plan));
        }
        self.open_scheduler(&id);
        self.start_notice_watcher(&id).await;
        Ok(json!({ "sessionId": id }))
    }

    /// Follows the session's notices until the connection ends. A local
    /// session starts at the beginning, which includes the notices queued when
    /// its controller was built. An attached session starts at the current
    /// cursor, so a reconnect does not replay old outcomes.
    pub(super) async fn start_notice_watcher(self: &Arc<Self>, session_id: &str) {
        let id = session_id.to_string();
        let controller = match &self.backend {
            Backend::Local(local) => local
                .session(&id)
                .map(|session| Arc::clone(&session.controller)),
            // An attached session's controller lives in serve; its notices are
            // polled over the socket below.
            Backend::Attach(_) => None,
        };
        let connection = Arc::clone(self);
        let stop = self.notice_stop.child_token();
        {
            let mut watchers = self.watching_notices.lock().expect("notice watchers");
            if let Some(current) = &controller
                && watchers
                    .get(&id)
                    .and_then(|watch| watch.controller.upgrade())
                    .is_some_and(|watched| Arc::ptr_eq(&watched, current))
            {
                return;
            }
            // A different client may have closed and reopened this session id.
            if let Some(previous) = watchers.insert(
                id.clone(),
                NoticeWatch {
                    controller: controller.as_ref().map(Arc::downgrade).unwrap_or_default(),
                    stop: stop.clone(),
                },
            ) {
                previous.stop.cancel();
            }
        }
        let (ready, start) = tokio::sync::watch::channel(false);
        self.notice_ready
            .lock()
            .expect("notice ready map")
            .insert(id.clone(), ready);
        match &self.backend {
            Backend::Local(_) => {
                let Some(controller) = controller else {
                    return;
                };
                let changed = controller.notices_changed();
                // This session owns the controller, so every notice it holds,
                // including one queued when it was built, is new to this client.
                let replies_changed = controller.wake_replies_changed();
                let (wake_connection, wake_controller) =
                    (Arc::clone(&connection), Arc::clone(&controller));
                let (wake_id, wake_stop, wake_start) = (id.clone(), stop.clone(), start.clone());
                tokio::spawn(async move {
                    if !notice_watcher_ready(wake_start, &wake_stop).await {
                        return;
                    }
                    watch_controller_notices(
                        wake_connection,
                        wake_controller,
                        wake_id,
                        wake_stop,
                        replies_changed,
                        0,
                        true,
                    )
                    .await;
                });
                tokio::spawn(async move {
                    if !notice_watcher_ready(start, &stop).await {
                        return;
                    }
                    watch_controller_notices(connection, controller, id, stop, changed, 0, false)
                        .await;
                });
            }
            Backend::Attach(relay) => {
                // An older serve has no wake-replies route; only this polling
                // stops then.
                let mut replies_after = tokio::select! {
                    biased;
                    () = stop.cancelled() => return,
                    result = relay.client.wake_replies(&id, 0) => match result {
                        Ok(initial) => Some(initial.last),
                        Err(otto_http_client::Error::Http { status: 404, .. }) => None,
                        Err(failure) => {
                            relay.fail(failure);
                            return;
                        }
                    },
                };
                let connection = Arc::clone(&connection);
                tokio::spawn(async move {
                    if !notice_watcher_ready(start, &stop).await {
                        return;
                    }
                    loop {
                        tokio::select! {
                            biased;
                            () = stop.cancelled() => return,
                            () = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
                        }
                        if let Some(replies_cursor) = replies_after {
                            let polled = match &connection.backend {
                                Backend::Attach(relay) => tokio::select! {
                                    biased;
                                    () = stop.cancelled() => return,
                                    result = relay.client.wake_replies(&id, replies_cursor) => result,
                                },
                                Backend::Local(_) => return,
                            };
                            match polled {
                                Ok(page) => {
                                    emit_notices(
                                        &connection,
                                        &id,
                                        page.notices.into_iter().map(|n| (n.id, n.text)).collect(),
                                        true,
                                    );
                                    replies_after = Some(page.last);
                                }
                                Err(otto_http_client::Error::Http { status: 404, .. }) => {
                                    replies_after = None;
                                }
                                Err(failure) => {
                                    if let Backend::Attach(relay) = &connection.backend {
                                        relay.fail(failure);
                                    }
                                    return;
                                }
                            }
                        }
                    }
                });
            }
        }
    }
}
