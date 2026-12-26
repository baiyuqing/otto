//! Tests for completion routing: replies for a previous session, the local
//! prompt admission reply, surface focus and errors after a reply, operation
//! receipts, and shared approval presentation.

use super::*;
use crate::tui::interaction::{Action as SurfaceAction, Field, Focus, Intent, Row};

const WORKSPACE: &str = "/work";
const SESSION: &str = "session";
const PREVIOUS: &str = "previous-session";

fn app() -> App {
    let remote = Remote::offline(Vec::new());
    let mut app = App::new(&Backend::Attach(&remote));
    app.info.workspace = WORKSPACE.into();
    app.info.session_id = SESSION.into();
    app
}

/// System rows added after the first `from` entries.
fn system_rows(app: &App, from: usize) -> Vec<String> {
    app.entries[from..]
        .iter()
        .filter(|entry| entry.kind == Some(EntryKind::System))
        .map(|entry| entry.raw.clone())
        .collect()
}

fn complete(app: &mut App, mutation: bool, ticket: Ticket, result: Result<Reply, String>) {
    app.apply_completion(Completion {
        mutation,
        ticket,
        result,
    });
}

fn operation(info: &Info, message: &str, history: Option<Vec<Message>>) -> Reply {
    Reply::Operation {
        message: message.into(),
        info: info.clone(),
        history,
        prompt: None,
    }
}

fn surface_keys(app: &App) -> Vec<String> {
    app.surfaces
        .iter()
        .map(|surface| surface.model.key())
        .collect()
}

/// The tag of the request `enqueue` added last.
fn last_ticket(app: &App) -> Ticket {
    app.requests.last().expect("an enqueued request").0.clone()
}

/// A presenter whose view changes once it receives a reply.
struct Switching {
    before: View,
    after: View,
    received: bool,
}

impl Presenter for Switching {
    fn key(&self) -> String {
        "switching".into()
    }
    fn view(&self) -> View {
        if self.received {
            self.after.clone()
        } else {
            self.before.clone()
        }
    }
    fn activate(&mut self, _: Activation) -> Transition {
        Transition::Stay
    }
    fn receive(&mut self, _: Reply) -> Transition {
        self.received = true;
        Transition::Stay
    }
}

/// A surface that holds approvals back while it is on top.
struct Panel;

impl Presenter for Panel {
    fn key(&self) -> String {
        "panel".into()
    }
    fn view(&self) -> View {
        View::default()
    }
    fn activate(&mut self, _: Activation) -> Transition {
        Transition::Stay
    }
    fn receive(&mut self, _: Reply) -> Transition {
        Transition::Stay
    }
    fn defers_approvals(&self) -> bool {
        true
    }
}

fn push(app: &mut App, presenter: Box<dyn Presenter>) -> u64 {
    app.transition(0, Transition::Push(presenter));
    app.surfaces.top().expect("pushed surface").id
}

fn approval(id: &str, workspace: &str, session: &str) -> otto_core::approval::Request {
    use otto_core::approval as a;
    a::Request {
        options: vec![],
        schema_version: 1,
        id: id.into(),
        revision: 1,
        kind: a::Kind::Confirmation,
        authority: a::Authority::Consent,
        scope: a::Scope {
            workspace: workspace.into(),
            session_id: session.into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: a::Subject {
            tool_call_id: String::new(),
            source: "test".into(),
            id: id.into(),
            version: "1".into(),
            details: "details".into(),
        },
        title: "Confirm".into(),
        reason: String::new(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state: a::State::Pending,
        decision: None,
        application: a::ApplicationState::NotRequired,
        application_error: String::new(),
        review: None,
    }
}

fn program_status(app: &mut App) -> String {
    let mut bytes = Vec::new();
    app.program_status.flush(&mut bytes);
    String::from_utf8(bytes).expect("UTF-8 records")
}

fn record(state: &str) -> String {
    format!("\x1b]7501;state={state}:app=otto\x1b\\")
}

mod previous_session {
    use super::*;

    fn ticket() -> Ticket {
        Ticket {
            workspace: WORKSPACE.into(),
            session: PREVIOUS.into(),
            surface: 0,
            generation: 1,
        }
    }

    fn rows_after(result: Result<Reply, String>) -> Vec<String> {
        let mut app = app();
        let before = app.entries.len();
        complete(&mut app, true, ticket(), result);
        system_rows(&app, before)
    }

    #[test]
    fn an_operation_error_names_the_previous_session() {
        assert_eq!(
            rows_after(Err("disk full".into())),
            ["Previous session operation (previous-session): disk full"]
        );
    }

    #[test]
    fn a_busy_rejection_adds_no_row_and_no_composer_notice() {
        let mut app = app();
        let before = app.entries.len();
        complete(
            &mut app,
            true,
            ticket(),
            Err(otto_controller::PROMPT_ACTIVE.into()),
        );
        assert!(system_rows(&app, before).is_empty());
        assert!(app.composer_notice_lines().is_empty());
    }

    #[test]
    fn a_receipt_message_names_the_previous_session() {
        let info = app().info;
        assert_eq!(
            rows_after(Ok(operation(&info, "Renamed to draft", None))),
            ["Previous session operation (previous-session): Renamed to draft"]
        );
    }

    #[test]
    fn a_receipt_without_a_message_reports_only_completion() {
        let info = app().info;
        assert_eq!(
            rows_after(Ok(operation(&info, "", None))),
            ["An operation completed for previous session previous-session"]
        );
    }

    #[test]
    fn a_management_reply_is_formatted_and_names_the_previous_session() {
        let reply = otto_controller::management::Reply::TaskCancelled("task-7".into());
        assert_eq!(
            rows_after(Ok(Reply::Management(reply))),
            ["Previous session operation (previous-session): Cancelled task: task-7"]
        );
    }

    #[test]
    fn a_steering_read_adds_no_row() {
        assert!(rows_after(Ok(Reply::Steering(Vec::new()))).is_empty());
    }
}

#[test]
fn a_local_prompt_reply_adds_a_pending_user_row_and_dispatches_the_prompt() {
    let mut app = app();
    let ticket = app.ticket(0, 1);
    complete(
        &mut app,
        true,
        ticket,
        Ok(Reply::LocalPrompt {
            text: "summarize the log".into(),
            input_id: "in-7".into(),
        }),
    );
    assert_eq!(
        app.entries.last(),
        Some(&Entry {
            id: "input-in-7".into(),
            input_id: "in-7".into(),
            kind: Some(EntryKind::User),
            raw: "summarize the log".into(),
            input_label: "[in-7] Tui / Direct / pending".into(),
            ..Entry::default()
        })
    );
    assert_eq!(
        app.drain_actions(),
        [Action::LocalPrompt {
            text: "summarize the log".into(),
            input_id: "in-7".into(),
            delivery: otto_core::model::InputDelivery::Direct,
        }]
    );
}

mod surface_replies {
    use super::*;

    fn field(id: &str) -> Field {
        Field {
            id: id.into(),
            label: id.into(),
            max_bytes: 64,
            ..Field::default()
        }
    }

    fn row(id: &str) -> Row {
        Row {
            id: id.into(),
            cells: vec![id.into()],
            detail: String::new(),
        }
    }

    fn open() -> SurfaceAction {
        SurfaceAction {
            id: "open".into(),
            label: "Open".into(),
            enabled: true,
            ..SurfaceAction::default()
        }
    }

    fn focus(app: &App, id: u64) -> Focus {
        app.surfaces
            .iter()
            .find(|surface| surface.id == id)
            .expect("surface")
            .state
            .focus
            .clone()
    }

    #[test]
    fn the_first_rows_of_a_reply_take_focus_from_a_field() {
        let mut app = app();
        let before = View {
            fields: vec![field("query")],
            ..View::default()
        };
        let after = View {
            rows: vec![row("first")],
            ..before.clone()
        };
        let id = push(
            &mut app,
            Box::new(Switching {
                before,
                after,
                received: false,
            }),
        );
        assert_eq!(focus(&app, id), Focus::Field("query".into()));
        app.enqueue(id, Request::Sessions);
        let ticket = last_ticket(&app);
        complete(&mut app, false, ticket, Ok(Reply::Sessions(Vec::new())));
        assert_eq!(focus(&app, id), Focus::Rows);
    }

    #[test]
    fn a_reply_to_a_surface_that_already_had_rows_keeps_the_focus() {
        let mut app = app();
        let view = View {
            rows: vec![row("first")],
            actions: vec![open()],
            ..View::default()
        };
        let id = push(
            &mut app,
            Box::new(Switching {
                before: view.clone(),
                after: view.clone(),
                received: false,
            }),
        );
        let surface = app.surfaces.top_mut().expect("surface");
        surface.state.handle(&view, Intent::NextFocus);
        assert_eq!(surface.state.focus, Focus::Actions);
        app.enqueue(id, Request::Sessions);
        let ticket = last_ticket(&app);
        complete(&mut app, false, ticket, Ok(Reply::Sessions(Vec::new())));
        assert_eq!(focus(&app, id), Focus::Actions);
    }

    #[test]
    fn a_failed_command_unlocks_the_surface_and_reports_the_error() {
        let mut app = app();
        let id = push(
            &mut app,
            Box::new(Switching {
                before: View::default(),
                after: View::default(),
                received: false,
            }),
        );
        app.enqueue(id, Request::Command(backend::Command::Rename("x".into())));
        let ticket = last_ticket(&app);
        let before = app.entries.len();
        complete(&mut app, true, ticket, Err("name already in use".into()));
        let state = &app.surfaces.top().expect("surface").state;
        assert!(!state.pending);
        assert_eq!(state.error.as_deref(), Some("name already in use"));
        assert_eq!(system_rows(&app, before), ["name already in use"]);
    }

    #[test]
    fn a_failed_read_stays_on_its_surface() {
        let mut app = app();
        let id = push(
            &mut app,
            Box::new(Switching {
                before: View::default(),
                after: View::default(),
                received: false,
            }),
        );
        app.enqueue(id, Request::Sessions);
        let ticket = last_ticket(&app);
        let before = app.entries.len();
        complete(&mut app, false, ticket, Err("sessions unavailable".into()));
        let state = &app.surfaces.top().expect("surface").state;
        assert!(!state.pending);
        assert_eq!(state.error.as_deref(), Some("sessions unavailable"));
        assert!(system_rows(&app, before).is_empty());
    }

    #[test]
    fn a_failed_read_for_a_closed_surface_is_reported_in_the_transcript() {
        let mut app = app();
        let id = push(
            &mut app,
            Box::new(Switching {
                before: View::default(),
                after: View::default(),
                received: false,
            }),
        );
        app.enqueue(id, Request::Sessions);
        let ticket = last_ticket(&app);
        app.transition(id, Transition::Close);
        assert!(!app.has_surface());
        let before = app.entries.len();
        complete(&mut app, false, ticket, Err("sessions unavailable".into()));
        assert_eq!(system_rows(&app, before), ["sessions unavailable"]);
    }
}

mod chat_surface {
    use super::*;

    #[test]
    fn a_read_error_is_not_reported() {
        let mut app = app();
        app.enqueue(0, Request::ApprovalSnapshot);
        let ticket = last_ticket(&app);
        let before = app.entries.len();
        complete(
            &mut app,
            false,
            ticket,
            Err("approval store unavailable".into()),
        );
        assert_eq!(app.entries.len(), before);
    }

    #[test]
    fn a_read_never_applies_an_operation_receipt() {
        let mut app = app();
        app.enqueue(0, Request::ApprovalSnapshot);
        let ticket = last_ticket(&app);
        let before = app.entries.len();
        let info = app.info.clone();
        complete(
            &mut app,
            false,
            ticket,
            Ok(operation(&info, "Session renamed", None)),
        );
        assert_eq!(app.entries.len(), before);
    }

    #[test]
    fn a_completed_session_change_releases_its_write() {
        let mut app = app();
        app.enqueue(0, Request::Command(backend::Command::NewSession));
        assert!(app.has_writes());
        let ticket = last_ticket(&app);
        let info = app.info.clone();
        complete(&mut app, true, ticket, Ok(operation(&info, "", None)));
        assert!(!app.has_writes());
    }

    #[test]
    fn history_from_a_receipt_releases_an_unknown_session_change() {
        let mut app = app();
        app.enqueue(0, Request::Command(backend::Command::NewSession));
        let unknown = last_ticket(&app);
        complete(
            &mut app,
            true,
            unknown,
            Err("operation outcome unknown".into()),
        );
        assert!(
            app.has_writes(),
            "an unknown session change keeps its write"
        );

        app.enqueue(0, Request::Command(backend::Command::Rename("x".into())));
        let rename = last_ticket(&app);
        let info = app.info.clone();
        complete(
            &mut app,
            true,
            rename,
            Ok(operation(&info, "", Some(Vec::new()))),
        );
        assert!(!app.has_writes());
    }
}

mod receipts {
    use super::*;

    fn receipt(app: &mut App, info: &Info, history: Option<Vec<Message>>) {
        let ticket = app.ticket(0, 1);
        complete(app, true, ticket, Ok(operation(info, "", history)));
    }

    #[test]
    fn history_for_the_same_session_keeps_the_cache_breakdown_state() {
        let mut app = app();
        app.cache_breakdown_complete = Some(true);
        let info = app.info.clone();
        receipt(&mut app, &info, Some(Vec::new()));
        assert_eq!(app.cache_breakdown_complete, Some(true));
    }

    #[test]
    fn history_without_usage_for_another_session_has_no_cache_breakdown_state() {
        let mut app = app();
        app.cache_breakdown_complete = Some(true);
        let mut info = app.info.clone();
        info.session_id = "next-session".into();
        receipt(&mut app, &info, Some(Vec::new()));
        assert_eq!(app.info.session_id, "next-session");
        assert_eq!(app.cache_breakdown_complete, None);
    }

    #[test]
    fn a_session_switch_without_a_buffered_prompt_restores_nothing() {
        let mut app = app();
        let mut info = app.info.clone();
        info.session_id = "next-session".into();
        let before = app.entries.len();
        receipt(&mut app, &info, None);
        assert!(system_rows(&app, before).is_empty());
    }

    #[tokio::test]
    async fn a_receipt_for_the_same_session_keeps_a_buffered_prompt() {
        let root = tempfile::tempdir().expect("temporary directory");
        let controller =
            otto_controller::fixtures::controller(root.path(), &root.path().join("sessions")).await;
        let mut app = App::new(&Backend::Local(&controller));
        assert!(app.buffer_prompt("first", &controller, tokio::time::Instant::now()));
        assert!(app.has_prompt_batch());
        let before = app.entries.len();
        let info = app.info.clone();
        receipt(&mut app, &info, None);
        assert!(app.has_prompt_batch());
        assert!(system_rows(&app, before).is_empty());
    }
}

mod approvals {
    use super::*;

    #[test]
    fn a_pending_request_of_this_session_blocks_the_program_status() {
        let mut app = app();
        assert_eq!(program_status(&mut app), record("idle"));
        app.sync_shared_approval(&[approval("a1", WORKSPACE, SESSION)]);
        assert_eq!(program_status(&mut app), record("blocked:kind=permission"));
    }

    #[test]
    fn decided_requests_and_requests_of_other_sessions_do_not_block() {
        let mut app = app();
        assert_eq!(program_status(&mut app), record("idle"));
        let mut decided = approval("decided", WORKSPACE, SESSION);
        decided.state = otto_core::approval::State::Approved;
        app.sync_shared_approval(&[
            decided,
            approval("elsewhere", "/elsewhere", SESSION),
            approval("other", WORKSPACE, "other-session"),
        ]);
        assert_eq!(program_status(&mut app), "");
    }

    #[test]
    fn an_approval_waits_while_the_top_surface_defers_and_opens_when_it_closes() {
        let mut app = app();
        let panel = push(&mut app, Box::new(Panel));
        app.sync_shared_approval(&[approval("a1", WORKSPACE, SESSION)]);
        assert_eq!(surface_keys(&app), ["panel"]);
        app.transition(panel, Transition::Close);
        assert_eq!(surface_keys(&app), ["approval:a1"]);
    }

    #[test]
    fn a_shown_approval_opens_a_surface() {
        let mut app = app();
        let request = approval("a1", WORKSPACE, SESSION);
        app.show_approval(features::Approval::shared(&request, true));
        assert_eq!(surface_keys(&app), ["approval:a1"]);
    }

    #[test]
    fn a_shown_approval_waits_for_a_deferring_surface_to_close() {
        let mut app = app();
        let panel = push(&mut app, Box::new(Panel));
        let request = approval("a1", WORKSPACE, SESSION);
        app.show_approval(features::Approval::shared(&request, true));
        assert_eq!(surface_keys(&app), ["panel"]);
        app.transition(panel, Transition::Close);
        assert_eq!(surface_keys(&app), ["approval:a1"]);
    }
}
