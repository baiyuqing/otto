//! Local-controller request handling and fork-point choices.

use super::*;

pub(super) fn check_scope(info: &Info, ticket: &Ticket) -> Result<(), String> {
    if info.workspace == ticket.workspace && info.session_id == ticket.session {
        Ok(())
    } else {
        Err("session changed; operation was not applied".into())
    }
}

pub(super) async fn blocking<T: Send + 'static>(
    controller: Arc<Controller>,
    f: impl FnOnce(&Controller) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || f(&controller))
        .await
        .map_err(|error| format!("backend task failed; reconcile state before retrying: {error}"))?
}

pub(super) async fn local(
    controller: Arc<Controller>,
    ticket: &Ticket,
    request: Request,
) -> Result<Reply, String> {
    let observer_scope = ticket.clone();
    match request {
        Request::Command(command) => {
            let input_id = match &command {
                Command::AdmitLocalInput { input_id, .. } => Some(input_id.clone()),
                _ => None,
            };
            if let Err(error) = check_scope(&controller.info(), ticket) {
                return Err(input_id.map_or(error.clone(), |id| {
                    format!(
                        "[{id}] {error}; recover in original session {} with /inputs",
                        ticket.session
                    )
                }));
            }
            let result = local_command(controller, command).await;
            result.map_err(|error| {
                input_id.map_or(error.clone(), |id| {
                    format!("[{id}] {error}; /inputs and /recover {id}; admission may be uncertain")
                })
            })
        }
        Request::Management(request) => {
            blocking(controller, move |c| {
                c.management(request).map(Reply::Management)
            })
            .await
        }
        request @ (Request::WorkspaceMemoryPage(_)
        | Request::WorkspaceMemoryDetail { .. }
        | Request::WorkspaceMemoryQuery { .. }) => {
            let reply = blocking(controller, move |c| {
                check_workspace_memory_scope(c, &observer_scope)?;
                let reply = workspace_memory(c, request);
                check_workspace_memory_scope(c, &observer_scope)?;
                Ok(reply)
            })
            .await
            .unwrap_or(WorkspaceMemoryReply::Unavailable(
                "Workspace memory is unavailable for this session. Reopen /memory workspace to try again.",
            ));
            // This is a surface-local read, including failures; never report it
            // through command receipts or transcript feedback after dismissal.
            Ok(Reply::WorkspaceMemory(reply))
        }
        request => {
            blocking(controller, move |c| match request {
                Request::LocalStatus => {
                    let status = local_status(c);
                    check_scope(&status.info, &observer_scope)?;
                    let header = c.current_session_opt().ok_or("session is closed")?.header();
                    if header.id != observer_scope.session
                        || header.workspace != observer_scope.workspace
                    {
                        return Err("session changed; status was not applied".into());
                    }
                    Ok(Reply::LocalStatus(status))
                }
                Request::ForkPoints => c.fork_points().map(|points| {
                    Reply::Sessions(fork_point_choices(
                        points
                            .into_iter()
                            .map(|point| (point.entry_id, point.prompt)),
                    ))
                }),
                Request::Sessions => c.list_sessions(50).map(|result| {
                    Reply::Sessions(
                        result
                            .sessions
                            .into_iter()
                            .map(|row| SessionChoice {
                                label: format!(
                                    "{}{}",
                                    if row.name.is_empty() {
                                        &row.id
                                    } else {
                                        &row.name
                                    },
                                    if row.current { " (current)" } else { "" }
                                ),
                                value: row.path,
                            })
                            .collect(),
                    )
                }),
                Request::Workflows => {
                    check_scope(&c.info(), &observer_scope)?;
                    let catalog =
                        otto_runtime::runtime::workflow::discover_definitions(c.builder())?;
                    Ok(Reply::Workflows(otto_http_client::WorkflowDefinitions {
                        definitions: catalog
                            .definitions()
                            .iter()
                            .map(|definition| otto_http_client::WorkflowDefinitionSummary {
                                name: super::workflow_display_text(&definition.name),
                                description: super::workflow_display_text(&definition.description),
                            })
                            .collect(),
                        diagnostic_count: catalog.diagnostics().len().min(100),
                    }))
                }
                Request::Models => Ok(Reply::Models(
                    c.model_summaries()
                        .into_iter()
                        .map(|mut row| {
                            row.thinking = c.model_effective_thinking(&row.selector);
                            row
                        })
                        .collect(),
                )),
                Request::Context => c
                    .context_report()
                    .map(Reply::Context)
                    .ok_or_else(|| "no session is open".into()),
                Request::SandboxPath(path) => {
                    c.resolve_sandbox_read_path(&path).map(Reply::SandboxPath)
                }
                Request::Agents(query) => c.builder().tasks_list(&query).map(Reply::Agents),
                Request::AgentDetail { parent, id } => {
                    let row = c
                        .builder()
                        .tasks_get(&parent, &id)?
                        .ok_or_else(|| "task not found".to_string())?;
                    let history = (!row.session_path.is_empty())
                        .then(|| otto_session::Store::read_transcript(&row.session_path).ok())
                        .flatten();
                    let missing = history.is_none();
                    Ok(Reply::AgentDetail {
                        row,
                        history: history.unwrap_or_default(),
                        missing,
                    })
                }
                Request::ObserverSnapshot => {
                    check_scope(&c.info(), &observer_scope)?;
                    c.observer_snapshot().map(Reply::ObserverSnapshot)
                }
                Request::WorkflowRuns { limit } => {
                    check_scope(&c.info(), &observer_scope)?;
                    let builder = c.builder();
                    let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
                    otto_runtime::workflow::observer::runs(&db, &builder.workspace_path, limit)
                        .map(Reply::WorkflowRuns)
                }
                Request::WorkflowRun(run) => {
                    check_scope(&c.info(), &observer_scope)?;
                    let builder = c.builder();
                    let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
                    otto_runtime::workflow::observer::run(&db, &builder.workspace_path, &run)
                        .map(|detail| Reply::WorkflowRun { run, detail })
                }
                Request::WorkflowStep { run, step } => {
                    check_scope(&c.info(), &observer_scope)?;
                    let builder = c.builder();
                    let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
                    otto_runtime::workflow::observer::step(
                        &db,
                        &builder.workspace_path,
                        &run,
                        &step,
                    )
                    .map(|detail| Reply::WorkflowStep { run, step, detail })
                }
                Request::WorkflowTranscript { run, step } => {
                    check_scope(&c.info(), &observer_scope)?;
                    let builder = c.builder();
                    let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
                    otto_runtime::workflow::observer::transcript_with(
                        &db,
                        &builder.workspace_path,
                        &run,
                        &step,
                        None,
                        Some(builder.storage.sessions()),
                    )
                    .map(|transcript| Reply::WorkflowTranscript {
                        run,
                        step,
                        transcript,
                    })
                }
                Request::WorkflowEvents { run, after } => {
                    check_scope(&c.info(), &observer_scope)?;
                    let builder = c.builder();
                    let db = std::path::Path::new(&builder.home).join(".otto/workflows.db");
                    let limit = super::WORKFLOW_EVENTS_LIMIT;
                    otto_runtime::workflow::observer::events(
                        &db,
                        &builder.workspace_path,
                        &run,
                        after,
                        limit,
                    )
                    .map(|page| Reply::WorkflowEvents { run, page })
                }
                Request::Reviews => {
                    let snapshot = c.approval_snapshot().map_err(|error| error.to_string())?;
                    let otto_runtime::app::management::Reply::MemoryCandidates(rows) =
                        c.management(otto_runtime::app::management::Request::MemoryReviewList)?
                    else {
                        return Err("unexpected memory review reply".into());
                    };
                    Ok(Reply::Reviews(
                        rows.into_iter()
                            .filter(|candidate| {
                                otto_runtime::memory::approval::is_human_pending(
                                    candidate,
                                    &snapshot.requests,
                                )
                            })
                            .collect(),
                    ))
                }
                Request::ApprovalSnapshot => c
                    .approval_snapshot()
                    .map(Reply::ApprovalSnapshot)
                    .map_err(|error| error.to_string()),
                Request::ApprovalActivity => {
                    let scope = c.approval_scope();
                    c.approval_snapshot().map_err(|error| error.to_string())?;
                    c.approval_service()
                        .activity_snapshot(&scope.workspace, Some(&scope.session_id))
                        .map(Reply::ApprovalActivity)
                        .map_err(|error| error.to_string())
                }
                Request::Command(_)
                | Request::Management(_)
                | Request::WorkspaceMemoryPage(_)
                | Request::WorkspaceMemoryDetail { .. }
                | Request::WorkspaceMemoryQuery { .. } => unreachable!(),
            })
            .await
        }
    }
}

fn check_workspace_memory_scope(controller: &Controller, ticket: &Ticket) -> Result<(), String> {
    let session = controller.current_session_opt().ok_or("no local session")?;
    let header = session.header();
    if header.workspace == ticket.workspace && header.id == ticket.session {
        Ok(())
    } else {
        Err("session changed".into())
    }
}

fn workspace_memory(controller: &Controller, request: Request) -> WorkspaceMemoryReply {
    match request {
        Request::WorkspaceMemoryPage(cursor) => {
            match controller.workspace_memory_page(cursor.as_deref()) {
                Ok(mut page) => {
                    let query_available = page
                        .recent
                        .as_mut()
                        .and_then(|recent| recent.query.take())
                        .is_some();
                    WorkspaceMemoryReply::Page {
                        page,
                        query_available,
                    }
                }
                Err(_) => WorkspaceMemoryReply::Unavailable(
                    "Could not read workspace memory. Press r to refresh.",
                ),
            }
        }
        Request::WorkspaceMemoryQuery { sent_at } => {
            WorkspaceMemoryReply::Text(controller.workspace_memory_query(sent_at))
        }
        Request::WorkspaceMemoryDetail { id, revision } => {
            match controller.workspace_memory_detail(&id, &revision) {
                Ok(detail) => WorkspaceMemoryReply::Text(detail),
                Err(_) => WorkspaceMemoryReply::Unavailable(
                    "Could not verify this record. Go back and refresh to try again.",
                ),
            }
        }
        _ => unreachable!(),
    }
}

pub(super) fn decide(
    c: &Controller,
    id: &str,
    allow: bool,
    feedback: &str,
    revision: Option<u64>,
) -> Result<(), String> {
    let scope = c.approval_scope();
    let request = c
        .approval_service()
        .get(id, &scope.workspace, Some(&scope.session_id))
        .map_err(|error| error.to_string())?;
    c.approval_service()
        .decide(
            id,
            &request.scope,
            revision.unwrap_or(request.revision),
            allow,
            feedback,
            &otto_runtime::approval::Actor::local("tui"),
        )
        .map_err(|error| error.to_string())?;
    c.approval_service()
        .apply_available(&scope.workspace)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Picker rows for fork points given oldest first: newest first, labelled
/// with the prompt's first line.
pub(crate) fn fork_point_choices(
    points: impl DoubleEndedIterator<Item = (String, String)>,
) -> Vec<SessionChoice> {
    points
        .rev()
        .map(|(entry_id, prompt)| SessionChoice {
            label: prompt
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or_default()
                .chars()
                .take(80)
                .collect(),
            value: entry_id,
        })
        .collect()
}

pub(super) fn forked_message(path: &str) -> String {
    format!("Forked: {path}\nThe prompt is in the editor; edit it or send it as is.")
}
