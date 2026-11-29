use super::*;
use crate::tui::app::workflow::{ACTIVITY_SURFACE, Activity, PAGE_SURFACE};
use crossterm::event::KeyModifiers;
use otto::workflow::observer::Snapshot;

fn request(app: &mut App, surface: u64) -> Ticket {
    let index = app
        .requests
        .iter()
        .position(|(ticket, _)| ticket.surface == surface)
        .unwrap();
    app.requests.remove(index).0
}

#[test]
fn workflow_key_dispatch_and_snapshot_lane_are_visible_only() {
    let (mut app, remote) = app();
    app.poll_workflow();
    assert!(
        app.requests
            .iter()
            .all(|(_, r)| !matches!(r, Request::WorkflowObserver(_)))
    );
    let activity = request(&mut app, ACTIVITY_SURFACE);
    press(&mut app, &remote, KeyCode::F(7));
    assert!(app.workflow_page().is_some());
    let first = request(&mut app, PAGE_SURFACE);
    let original = app.composer.input.clone();
    app.apply_completion(Completion {
        ticket: first,
        mutation: false,
        result: Ok(Reply::WorkflowObserver(Snapshot::default())),
    });
    assert!(app.workflow_page().is_some());
    app.apply_completion(Completion {
        ticket: activity,
        mutation: false,
        result: Ok(Reply::WorkflowActivity {
            running: 1,
            waiting: 0,
        }),
    });
    assert_eq!(
        app.workflow.activity,
        Activity::Known {
            running: 1,
            waiting: 0
        }
    );
    press(&mut app, &remote, KeyCode::Esc);
    assert!(app.workflow_page().is_none());
    assert_eq!(app.composer.input, original);
    app.poll_workflow();
    assert!(
        app.requests
            .iter()
            .all(|(_, r)| !matches!(r, Request::WorkflowObserver(_)))
    );
}

#[test]
fn workflow_close_reopen_and_scope_change_discard_stale_reads() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    let stale = request(&mut app, PAGE_SURFACE);
    press(&mut app, &remote, KeyCode::F(7));
    press(&mut app, &remote, KeyCode::F(7));
    let fresh = request(&mut app, PAGE_SURFACE);
    assert!(!app.apply_completion(Completion {
        ticket: stale,
        mutation: false,
        result: Err("stale".into())
    }));
    assert!(app.apply_completion(Completion {
        ticket: fresh,
        mutation: false,
        result: Err("fresh".into())
    }));
    app.info.workspace = "/another-workspace".into();
    app.poll_workflow();
    assert_eq!(app.workflow.activity, Activity::Unknown);
    let new_scope = request(&mut app, PAGE_SURFACE);
    assert_eq!(new_scope.workspace, app.info.workspace);
    assert!(app.apply_completion(Completion {
        ticket: new_scope,
        mutation: false,
        result: Ok(Reply::WorkflowObserver(Snapshot::default()))
    }));
}

#[test]
fn workflow_activity_transitions_and_failed_reads_hide_hint() {
    let (mut app, remote) = app();
    app.poll_workflow();
    let first = request(&mut app, ACTIVITY_SURFACE);
    assert!(app.apply_completion(Completion {
        ticket: first,
        mutation: false,
        result: Ok(Reply::WorkflowActivity {
            running: 1,
            waiting: 1
        })
    }));
    assert!(crate::tui::render::footer_text(&app).contains("workflow waiting · F7 to view"));
    app.workflow.activity_refreshed = None;
    app.poll_workflow();
    let second = request(&mut app, ACTIVITY_SURFACE);
    assert!(app.apply_completion(Completion {
        ticket: second,
        mutation: false,
        result: Ok(Reply::WorkflowActivity {
            running: 0,
            waiting: 0
        })
    }));
    assert!(!crate::tui::render::footer_text(&app).contains("workflow waiting"));
    app.workflow.activity_refreshed = None;
    app.poll_workflow();
    let third = request(&mut app, ACTIVITY_SURFACE);
    assert!(app.apply_completion(Completion {
        ticket: third,
        mutation: false,
        result: Err("unavailable".into())
    }));
    assert_eq!(app.workflow.activity, Activity::Unknown);
    press(&mut app, &remote, KeyCode::F(7));
    assert!(app.workflow_page().is_some());
}

#[test]
fn workflow_reads_coalesce_and_session_operations_invalidate_queued_reads() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    for _ in 0..20 {
        app.poll_workflow();
    }
    assert_eq!(
        app.requests
            .iter()
            .filter(|(t, _)| t.surface == PAGE_SURFACE)
            .count(),
        1
    );
    assert_eq!(
        app.requests
            .iter()
            .filter(|(t, _)| t.surface == ACTIVITY_SURFACE)
            .count(),
        1
    );
    let stale = request(&mut app, PAGE_SURFACE);
    app.enqueue(0, Request::Command(backend::Command::NewSession));
    assert!(
        app.requests
            .iter()
            .all(|(t, _)| t.surface != ACTIVITY_SURFACE)
    );
    assert!(!app.apply_completion(Completion {
        ticket: stale,
        mutation: false,
        result: Err("old session".into())
    }));
    app.session_changes.clear();
    app.poll_workflow();
    assert_eq!(
        app.requests
            .iter()
            .filter(|(t, _)| t.surface == PAGE_SURFACE)
            .count(),
        1
    );
    assert_eq!(app.workflow.activity, Activity::Unknown);
}

#[test]
fn workflow_f6_returns_to_existing_observer_and_disabled_key_is_inert() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    press(&mut app, &remote, KeyCode::F(6));
    assert!(app.workflow_page().is_none());
    assert!(app.observer.active);
    app.observer.bindings =
        crate::tui::observer::bindings::Bindings::parse(&otto_core::config::ui::ObserverBindings {
            workflow: String::new(),
            ..Default::default()
        })
        .unwrap();
    press(&mut app, &remote, KeyCode::F(7));
    assert!(app.workflow_page().is_none());
}

#[test]
fn workflow_run_switch_coalesces_and_rejects_old_selection_response() {
    use otto::workflow::observer::RunSummary;
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    let first = request(&mut app, PAGE_SURFACE);
    let snapshot = Snapshot {
        runs: ["a", "b"]
            .into_iter()
            .map(|id| RunSummary {
                id: id.into(),
                workflow: "pipeline".into(),
                status: "running".into(),
            })
            .collect(),
        selected: None,
    };
    assert!(app.apply_completion(Completion {
        ticket: first,
        mutation: false,
        result: Ok(Reply::WorkflowObserver(snapshot)),
    }));
    // A refresh for a is already in flight when the picker chooses b.
    app.workflow.page_refreshed = None;
    app.poll_workflow();
    let old = request(&mut app, PAGE_SURFACE);
    press(&mut app, &remote, KeyCode::Char('r'));
    press(&mut app, &remote, KeyCode::Down);
    press(&mut app, &remote, KeyCode::Enter);
    assert_eq!(
        app.workflow_page().unwrap().selected_run().as_deref(),
        Some("b")
    );
    assert!(app.requests.iter().all(|(t, _)| t.surface != PAGE_SURFACE));
    assert!(!app.apply_completion(Completion {
        ticket: old,
        mutation: false,
        result: Err("old a".into())
    }));
    app.poll_workflow();
    assert!(
        app.requests
            .iter()
            .any(|(_, r)| matches!(r, Request::WorkflowObserver(Some(id)) if id == "b"))
    );
}

#[test]
fn workflow_does_not_capture_approval_surface_keys() {
    let (mut app, remote) = app();
    press(&mut app, &remote, KeyCode::F(7));
    app.sync_shared_approval(&[approval("workflow-approval")]);
    assert!(app.has_surface());
    press(&mut app, &remote, KeyCode::Esc);
    assert!(app.workflow_page().is_some());
    assert!(!app.has_surface());
}

#[test]
fn workflow_binding_collision_rejected_without_stealing_f6() {
    let mut config = otto_core::config::ui::ObserverBindings::default();
    config.workflow = "F6".into();
    assert!(crate::tui::observer::bindings::Bindings::parse(&config).is_err());
    config.toggle = "F8".into();
    config.workflow = "F7".into();
    let (mut app, remote) = app();
    app.observer.bindings = crate::tui::observer::bindings::Bindings::parse(&config).unwrap();
    press(&mut app, &remote, KeyCode::F(8));
    assert!(app.observer.active);
    assert!(app.workflow_page().is_none());
    app.handle_key(
        KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE),
        &Backend::Attach(&remote),
        &CancellationToken::new(),
    );
    assert!(app.workflow_page().is_some());
    assert!(!app.observer.active);
}
