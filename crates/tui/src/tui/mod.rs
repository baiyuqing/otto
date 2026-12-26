//! The terminal frontend (ratatui + crossterm).
//!
//! [`run`] is the entry point `otto_cli::run` dispatches to for `--ui tui` (or `--ui
//! auto` on a terminal). It owns the alternate screen / raw mode lifecycle,
//! reads keys on a background task the way `cli::repl`'s `spawn_reader` reads
//! lines, and drives `app::App` against the same [`Controller`] the REPL
//! uses.
//!
//! Sub-agent wake turns: the idle loop also selects on the task registry's
//! update signal and runs an empty-text turn whenever a notification is
//! pending, matching [`crate::cli::repl::Repl`]. There is no second scheduler.

mod app;
mod approval_display;
pub mod attach;
mod backend;
mod commands;
mod entries;
mod features;
mod frame_gate;
#[cfg(test)]
mod full_repaint_tests;
pub(crate) mod gutter;
mod image_input;
mod input;
mod interaction;
#[cfg(unix)]
mod job_control;
mod layout;
mod live_recall;
mod markdown;
mod program_status;
mod render;
#[cfg(test)]
mod scroll_tests;
mod selection;
mod transcript;
mod transcript_selection;
#[cfg(test)]
mod transcript_selection_tests;
mod widgets;

use std::future::Future;
use std::io;
use std::sync::Arc;

use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event as TermEvent, KeyEvent, KeyEventKind,
    MouseButton, MouseEventKind,
};
use otto_agent::Event;
use otto_core::agent_error::AgentError;
use otto_events::{WireEvent, to_wire, to_wire_compaction};
use ratatui::Terminal;
use ratatui::backend::Backend;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::cli::login;
use crate::cli::repl::{Error as ReplError, is_fatal_persistence};
use crate::cli::repl_commands;
use otto_controller::Controller;

use app::{Action, App};
use selection::{DragPhase, Selection};

mod observer;
mod operations;
mod terminal_input;
mod terminal_title;
mod turns;
use operations::*;
pub use terminal_input::reset_terminal_input_modes_after_panic;
use terminal_input::*;
use turns::*;

/// Runs the terminal frontend to completion.
///
/// Enters the alternate screen, raw mode, and mouse capture, all restored on
/// return and panic.
pub async fn run(
    controller: &Arc<Controller>,
    cancel: &CancellationToken,
) -> Result<(), ReplError> {
    run_with_observer_bindings(controller, cancel, &Default::default(), Default::default()).await
}

/// Runs the TUI with client-local observer keys, validated before raw mode.
/// `resume` reports the command that resumes the session to a supporting
/// terminal; pass a default value to report nothing.
pub async fn run_with_observer_bindings(
    controller: &Arc<Controller>,
    cancel: &CancellationToken,
    bindings: &otto_config::ui::ObserverBindings,
    resume: crate::program_resume::ProgramResume,
) -> Result<(), ReplError> {
    let bindings = observer::bindings::Bindings::parse(bindings)
        .map_err(|error| io_error(io::Error::new(io::ErrorKind::InvalidInput, error)))?;
    let mut terminal = ratatui::try_init().map_err(io_error)?;
    let mut input = TerminalInput::new();
    if let Err(error) = input.enable_terminal() {
        let _ = ratatui::try_restore();
        return Err(io_error(error));
    }
    let title = terminal_title::TerminalTitle::enter().await;
    let mut keys = spawn_key_reader();
    let result = run_app(
        &mut terminal,
        controller,
        cancel,
        &mut keys,
        bindings,
        resume,
    )
    .await;
    drop(title);
    let _ = input.restore_terminal();
    let _ = ratatui::try_restore();
    result
}

/// Applies one end of a left-button drag, redraws, and returns the text to
/// put on the clipboard when the drag ended on something.
///
/// The text is read inside the draw closure, from the buffer the frame is
/// being rendered into. It cannot be read afterwards from
/// `Terminal::current_buffer_mut`: `Terminal::draw` finishes by calling
/// `swap_buffers`, which resets the other buffer and then makes it current,
/// so after a draw that accessor returns a blank screen.
///
/// A press without movement is a plain click, which clears the previous
/// selection and copies nothing.
fn apply_selection<B: Backend>(
    app: &mut App,
    terminal: &mut Terminal<B>,
    phase: DragPhase,
    col: u16,
    row: u16,
) -> Result<Option<String>, ReplError> {
    let document = !matches!(&app.screen, app::Screen::Observer)
        && !app.has_surface()
        && app.transcript_selection.apply(phase, col, row);
    if document {
        app.selection = None;
        redraw(terminal, app)?;
        return Ok(if phase == DragPhase::End {
            app.transcript_selection.text(app)
        } else {
            None
        });
    }
    match phase {
        DragPhase::Start if app.has_surface() => {
            app.selection =
                popup_clip(&app.geometry, col, row).map(|clip| Selection::within(clip, col, row));
            // A press outside the popup selects nothing and needs no redraw.
            if app.selection.is_none() {
                return Ok(None);
            }
        }
        DragPhase::Start => app.selection = Some(Selection::new(col, row)),
        // A drag that started before Otto was listening has no anchor.
        DragPhase::Extend | DragPhase::End => match app.selection.as_mut() {
            Some(selection) => selection.extend(col, row),
            None => return Ok(None),
        },
    }
    // Only a release decides a selection was a plain click: a press always
    // starts out empty, and so does a drag that has not left its anchor yet.
    if phase == DragPhase::End && app.selection.is_some_and(|it| it.is_empty()) {
        app.selection = None;
    }
    let copying = phase == DragPhase::End && app.selection.is_some();

    let mut text = None;
    app.program_status.flush_stdout();
    terminal
        .draw(|frame| {
            render::draw(frame, app);
            if copying && let Some(selection) = &app.selection {
                text = Some(selection.text(frame.buffer_mut()));
            }
        })
        .map_err(draw_error)?;
    Ok(text)
}

/// Where a drag that starts at `(col, row)` in a popup may select: inside
/// the document's frame when it starts there, so the frame's border is not
/// copied, otherwise anywhere inside the popup. Outside the popup: nowhere.
fn popup_clip(geometry: &widgets::Geometry, col: u16, row: u16) -> Option<ratatui::layout::Rect> {
    let point = ratatui::layout::Position::new(col, row);
    let panel = geometry.panel.filter(|panel| panel.contains(point))?;
    let document = geometry.document_text.filter(|text| text.contains(point));
    Some(document.unwrap_or(panel))
}

fn draw_error<E: std::fmt::Display>(error: E) -> ReplError {
    io_error(std::io::Error::other(error.to_string()))
}

/// What the idle loop woke up for. Keys stay one branch and the task-registry
/// watch is the other, so a pending notification can start a turn without a
/// keypress.
enum IdleEvent {
    Input(Option<TuiEvent>),
    PromptBatchReady,
    Registry(bool),
    Tick,
    Animation,
    FeaturesTick,
    Completion(Box<backend::Completion>),
    Notices,
}

/// Draws only the current UI snapshot. Backend reads run independently.
fn redraw<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> Result<(), ReplError> {
    app.program_status.flush_stdout();
    let full_repaint = std::mem::take(&mut app.full_repaint);
    terminal
        .draw(|frame| {
            render::draw(frame, app);
            if full_repaint {
                force_every_cell(frame.buffer_mut());
            }
        })
        .map(|_| ())
        .map_err(draw_error)
}

/// Marks every cell of the frame as always updated, so the diff writes blank
/// cells too and overwrites terminal cells that went stale after a turn.
/// `Terminal::clear` is not used: it queries the cursor position and clears
/// the screen visibly. `diff_option` takes part in `Cell` equality, so the
/// following frame is also written in full once, which is accepted. `Skip` and
/// `ForcedWidth` cells keep their option.
fn force_every_cell(buffer: &mut ratatui::buffer::Buffer) {
    use ratatui::buffer::CellDiffOption;
    for cell in &mut buffer.content {
        if cell.diff_option == CellDiffOption::None {
            cell.set_diff_option(CellDiffOption::AlwaysUpdate);
        }
    }
}

async fn run_app<B: Backend>(
    terminal: &mut Terminal<B>,
    controller: &Arc<Controller>,
    cancel: &CancellationToken,
    keys: &mut mpsc::Receiver<TuiEvent>,
    bindings: observer::bindings::Bindings,
    resume: crate::program_resume::ProgramResume,
) -> Result<(), ReplError> {
    let backend = app::Backend::Local(controller);
    let mut app = App::new(&backend);
    app.observer.bindings = bindings;
    app.program_resume = resume;
    app.enable_program_status::<B>();
    app.driver = Some(backend::Driver::new(backend::Connection::Local(
        Arc::clone(controller),
    )));
    app.refresh_steering();
    let mut updates: Option<(
        Arc<dyn otto_core::mailbox::Mailbox>,
        otto_assembly::mailbox_updates::Updates,
    )> = None;
    let mut notices = controller.notices_changed();
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut frames = render::spinner_interval();
    let mut feature_tick = tokio::time::interval(std::time::Duration::from_secs(2));
    feature_tick.reset();
    // The session whose saved turn queue was restored; a `/resume` or
    // `/new` changes the session and restores again.
    let mut restored_session = String::new();
    redraw(terminal, &mut app)?;
    loop {
        for text in controller.take_notices() {
            app.push_system(text);
        }
        app.report_program_resume(&backend);
        let session_id = app.info.session_id.clone();
        if session_id != restored_session {
            restored_session = session_id;
            if let Err(error) =
                run_restored_prompts(&mut app, terminal, keys, controller, cancel).await
            {
                propagate_turn_error(error)?;
            }
        }
        if controller.take_bell() {
            use std::io::Write as _;
            let mut stdout = io::stdout();
            let _ = stdout.write_all(b"\x07").and_then(|()| stdout.flush());
        }
        match controller.notification_mailbox() {
            Some(tasks)
                if updates
                    .as_ref()
                    .is_none_or(|(held, _)| !Arc::ptr_eq(held, &tasks)) =>
            {
                let receiver = otto_assembly::mailbox_updates::updates(tasks.as_ref());
                updates = Some((Arc::clone(&tasks), receiver));
            }
            None => updates = None,
            _ => {}
        }
        let batch_deadline = app.prompt_batch_deadline(controller);
        // Give an already-submitted direct prompt its undo window before
        // admitting a background wake.
        let batching = app.has_prompt_batch();
        let event = {
            let batch_ready = async {
                match batch_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            };
            let registry = async {
                match updates.as_mut() {
                    Some((_, receiver)) => receiver.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                _=cancel.cancelled()=>{
                    app.recall_prompt_batch();
                    return Err(ReplError::Cancelled);
                },
                _=batch_ready=>IdleEvent::PromptBatchReady,
                input=keys.recv()=>IdleEvent::Input(input),
                result=app.next_completion()=>IdleEvent::Completion(Box::new(result)),
                open=registry, if !batching=>IdleEvent::Registry(open),
                _=tick.tick()=>IdleEvent::Tick,
                _=frames.tick()=>IdleEvent::Animation,
                _=feature_tick.tick()=>IdleEvent::FeaturesTick,
                _=notices.changed()=>IdleEvent::Notices,
            }
        };
        let mut should_redraw = match event {
            IdleEvent::Input(None) => {
                app.recall_prompt_batch();
                drain_writes(&mut app).await;
                return Ok(());
            }
            IdleEvent::Input(Some(event)) => {
                if let Some(action) =
                    apply_input(&mut app, terminal, event, cancel, &backend).await?
                {
                    app.restore_action(action);
                }
                true
            }
            IdleEvent::PromptBatchReady => {
                if let Some(action) =
                    app.flush_prompt_batch(controller, tokio::time::Instant::now())
                {
                    app.queue_action(action);
                }
                true
            }
            IdleEvent::Completion(completion) => app.apply_completion(*completion),
            IdleEvent::Tick => {
                app.poll_local_status();
                app.request_approvals();
                app.poll_steering();
                false
            }
            IdleEvent::Animation => {
                app.poll_observer();
                render::animation_tick(&mut app)
            }
            IdleEvent::FeaturesTick => {
                app.tick_features();
                false
            }
            IdleEvent::Notices => true,
            IdleEvent::Registry(false) => {
                updates = None;
                false
            }
            IdleEvent::Registry(true) => {
                if let Err(error) = run_wake(&mut app, terminal, keys, controller, cancel).await {
                    propagate_turn_error(error)?;
                }
                true
            }
        };
        if !app.busy()
            && !app.has_writes()
            && !app.has_prompt_batch()
            && let Some(queued) = app.submit_queued_input(&backend, cancel)
        {
            app.queue_action(queued);
        }
        while let Some(action) = app.next_action() {
            should_redraw = true;
            match action {
                Action::Exit => {
                    app.recall_prompt_batch();
                    // A user decision; a signal or a lost terminal leaves the
                    // record in place for the terminal to resume.
                    app.end_program_resume();
                    drain_writes(&mut app).await;
                    return Ok(());
                }
                Action::CancelTurn => {}
                Action::ImagePrompt => {
                    if app.draft_images.is_empty() {
                        continue;
                    }
                    if let Err(error) = controller.validate_images(&app.draft_images) {
                        app.push_system(format!("Image prompt not sent; draft retained. {error}"));
                        continue;
                    }
                    let line = app.composer.take().unwrap_or_default();
                    let images = std::mem::take(&mut app.draft_images);
                    controller.set_next_input_id(None);
                    controller.set_next_input_provenance(Some(
                        otto_core::model::InputProvenance::local(
                            otto_core::model::InputSource::Tui,
                        ),
                    ));
                    let result = run_turn(
                        &mut app, terminal, keys, controller, cancel, line, None, images,
                    )
                    .await;
                    controller.set_next_input_provenance(None);
                    match result {
                        Ok(()) => {
                            let _ = app.refresh(&backend);
                        }
                        Err(error) => propagate_turn_error(error)?,
                    }
                    if let Some(action) = app.submit_queued_input(&backend, cancel) {
                        app.queue_action(action);
                    }
                }
                action @ (Action::Prompt(_)
                | Action::QueuedPrompt(_)
                | Action::LocalPrompt { .. }) => {
                    let (line, input_id, delivery) = match action {
                        Action::Prompt(line) => (line, None, Default::default()),
                        Action::QueuedPrompt(line) => {
                            (line, None, otto_core::model::InputDelivery::Queued)
                        }
                        Action::LocalPrompt {
                            text,
                            input_id,
                            delivery,
                        } => (text, Some(input_id), delivery),
                        _ => unreachable!(),
                    };
                    let mut provenance = otto_core::model::InputProvenance::local(
                        otto_core::model::InputSource::Tui,
                    );
                    provenance.delivery = delivery;
                    controller.set_next_input_provenance(Some(provenance));
                    controller.set_next_input_id(input_id.clone());
                    if let Some(id) = &input_id {
                        match controller.update_input_submission(
                            id,
                            "accepted",
                            Some(provenance.delivery),
                        ) {
                            Ok(()) => app.push_system(format!(
                                "[{id}] Tui / {:?} / accepted",
                                provenance.delivery
                            )),
                            Err(error) => {
                                app.push_system(format!(
                                    "[{id}] NOT started: {error}; /recover {id}"
                                ));
                                if let Some(entry) =
                                    app.entries.iter_mut().find(|entry| entry.input_id == *id)
                                {
                                    entry.input_label = format!(
                                        "[{id}] failed before start · /recover {id} to inspect draft"
                                    );
                                }
                                app.settle_pinned_input(
                                    id,
                                    &line,
                                    app::SendOutcome::Uncertain,
                                    String::new(),
                                );
                                controller.set_next_input_id(None);
                                controller.set_next_input_provenance(None);
                                continue;
                            }
                        }
                    }
                    if let Some(id) = &input_id
                        && let Some(entry) =
                            app.entries.iter_mut().find(|entry| entry.input_id == *id)
                    {
                        entry.input_label = format!(
                            "[{id}] {} / accepted (not yet delivery evidence)",
                            provenance.label()
                        );
                    }
                    let sent_text = line.clone();
                    let result = run_turn(
                        &mut app,
                        terminal,
                        keys,
                        controller,
                        cancel,
                        line,
                        input_id.as_deref(),
                        Vec::new(),
                    )
                    .await;
                    controller.set_next_input_id(None);
                    if let Some(id) = &input_id {
                        let (status, outcome) = if controller.has_input(id) {
                            ("delivered", app::SendOutcome::Delivered)
                        } else if app.queued_input.contains_id(id) {
                            ("queued", app::SendOutcome::Requeued)
                        } else {
                            (
                                "uncertain: turn ended without delivery evidence",
                                app::SendOutcome::Uncertain,
                            )
                        };
                        app.settle_pinned_input(
                            id,
                            &sent_text,
                            outcome,
                            format!("[{id}] {} / {status}", provenance.label()),
                        );
                        if let Err(error) = controller.update_input_submission(id, status, None) {
                            app.push_system(format!("[{id}] status save failed: {error}; inspect /inputs before retrying"));
                        }
                        if let Some(entry) = app
                            .entries
                            .iter_mut()
                            .find(|entry| entry.id == format!("input-{id}"))
                        {
                            entry.input_label = format!("[{id}] {} / {status}", provenance.label());
                        }
                        app.push_system(format!("[{id}] {status}; /inputs for recovery status"));
                    }
                    if let Err(error) = result {
                        propagate_turn_error(error)?;
                    }
                    if let Some(action) = app.submit_queued_input(&backend, cancel) {
                        app.queue_action(action);
                    }
                }
                Action::Compact(focus) => {
                    if let Err(error) =
                        run_compact(&mut app, terminal, keys, controller, cancel, focus).await
                    {
                        propagate_turn_error(error)?;
                    }
                }
                Action::Login(args) => {
                    login_dispatch(&mut app, terminal, keys, controller, &args, cancel).await
                }
                Action::McpLogin(name) => {
                    mcp_login_dispatch(&mut app, terminal, keys, controller, &name, cancel).await
                }
            }
            if !app.busy()
                && let Some(queued) = app.submit_queued_input(&backend, cancel)
            {
                app.queue_action(queued);
            }
        }
        app.poll_observer();
        if should_redraw {
            redraw(terminal, &mut app)?;
        }
    }
}

async fn drain_writes(app: &mut App) {
    let completions = match &mut app.driver {
        Some(driver) => driver.drain_pending_writes().await,
        None => Vec::new(),
    };
    for completion in completions {
        app.apply_completion(completion);
    }
}

async fn apply_input<B: Backend>(
    app: &mut App,
    terminal: &mut Terminal<B>,
    event: TuiEvent,
    cancel: &CancellationToken,
    backend: &app::Backend<'_>,
) -> Result<Option<Action>, ReplError> {
    let pressed = app.link_press.take();
    let pressed_banner = app.unread_press.take();
    match event {
        #[cfg(unix)]
        TuiEvent::Suspend(_reader_parked) => {
            app.transcript_selection.reset();
            app.program_status.suspend();
            let result = job_control::suspend(terminal).await;
            app.program_status.resume();
            app.program_status.flush_stdout();
            app.report_program_resume_again(backend);
            result?;
            Ok(None)
        }
        TuiEvent::Key(key) => {
            app.hint_press = None;
            app.selection = None;
            Ok(app.handle_key(key, backend, cancel))
        }
        TuiEvent::Paste(text) => {
            app.transcript_selection.reset();
            app.insert_text(&text);
            Ok(None)
        }
        TuiEvent::Wheel { up, steps } => {
            for _ in 0..steps {
                app.scroll_wheel(up);
            }
            Ok(None)
        }
        TuiEvent::Select { phase, col, row } => {
            if app.has_surface() {
                if phase == DragPhase::Start {
                    focus_surface(app, col, row);
                }
                if let Some(text) = apply_selection(app, terminal, phase, col, row)?
                    && let Err(error) = selection::copy(&text)
                {
                    app.push_system(format!("copy: {error}"));
                }
            } else if matches!(&app.screen, app::Screen::Observer) {
                if phase == DragPhase::Start && !app.observer.toggle_at(col, row) {
                    app.observer.focus_at(col, row);
                }
            } else {
                let on_banner = app
                    .unread_banner
                    .contains(ratatui::layout::Position::new(col, row));
                if phase == DragPhase::Start && on_banner {
                    app.unread_press = Some((col, row));
                } else if phase == DragPhase::End && on_banner && pressed_banner == Some((col, row))
                {
                    app.selection = None;
                    app.transcript_selection.reset();
                    app.follow_bottom();
                    return Ok(None);
                }
                // Only a completed click on the same real hint activates it;
                // any movement keeps the normal selection and copy behavior.
                let hint_press = phase == DragPhase::Start
                    && app.transcript_selection.tool_hint_at(app, col, row);
                if hint_press {
                    app.hint_press = Some((col, row));
                } else if matches!(phase, DragPhase::Start | DragPhase::Extend) {
                    app.hint_press = None;
                }
                let activated = phase == DragPhase::End
                    && app.hint_press.take() == Some((col, row))
                    && app.transcript_selection.tool_hint_at(app, col, row);
                if phase == DragPhase::Start && !hint_press {
                    app.link_press = app
                        .transcript_selection
                        .link_at(app, col, row)
                        .map(|url| (col, row, url));
                }
                if phase == DragPhase::End
                    && let Some((x, y, url)) = pressed
                    && (x, y) == (col, row)
                    && app.transcript_selection.link_at(app, col, row).as_ref() == Some(&url)
                {
                    app.transcript_selection.reset();
                    app.selection = None;
                    if let Err(error) = crate::cli::login::launch_browser(&url) {
                        app.push_system(format!("Open browser: {error}"));
                    }
                } else if activated {
                    app.transcript_selection.reset();
                    app.selection = None;
                    app.show_details = !app.show_details;
                } else if let Some(text) = apply_selection(app, terminal, phase, col, row)?
                    && let Err(error) = selection::copy(&text)
                {
                    app.push_system(format!("copy: {error}"));
                }
            }
            Ok(None)
        }
        TuiEvent::Redraw => Ok(None),
    }
}

fn focus_surface(app: &mut App, col: u16, row: u16) {
    let point = ratatui::layout::Position::new(col, row);
    let Some(surface) = app.surfaces.top_mut() else {
        return;
    };
    focus_surface_state(&mut surface.state, &app.geometry, point);
}

fn focus_surface_state(
    state: &mut interaction::State,
    geometry: &widgets::Geometry,
    point: ratatui::layout::Position,
) {
    use interaction::Focus;
    if geometry.rows.is_some_and(|rect| rect.contains(point)) {
        state.focus = Focus::Rows;
    } else if let Some((id, _)) = geometry
        .fields
        .iter()
        .find(|(_, rect)| rect.contains(point))
    {
        state.focus = Focus::Field(id.clone());
    } else if let Some((id, _)) = geometry
        .actions
        .iter()
        .find(|(_, rect)| rect.contains(point))
    {
        state.focus = Focus::Actions;
        state.selected_action = Some(id.clone());
    }
}

#[cfg(test)]
mod tests;

/// Built-in slash command names in catalog order, for tests of other frontends.
#[cfg(test)]
pub(crate) fn catalog_command_names() -> Vec<&'static str> {
    features::Catalog::default()
        .entries()
        .iter()
        .map(|entry| entry.name)
        .collect()
}

#[cfg(test)]
mod input_routing_tests;
#[cfg(test)]
mod run_app_tests;
#[cfg(all(test, unix))]
mod terminal_ownership_tests;
