//! The default `Presenter` methods as the app uses them: the flow key of
//! `CloseFlow`, the Retry action of a failed read, periodic refresh on ticks,
//! and approvals over another surface.

use super::*;
use otto_controller::management::{Reply as ManagementReply, Request as Management, SkillManager};

fn document(key: &str) -> Box<dyn Presenter> {
    Box::new(features::Document {
        key: key.into(),
        title: format!("{key} title"),
        text: String::new(),
    })
}

fn keys(app: &App) -> Vec<String> {
    app.surfaces
        .iter()
        .map(|surface| surface.model.key())
        .collect()
}

fn complete(app: &mut App, index: usize, result: Result<Reply, String>) {
    let ticket = app.requests[index].0.clone();
    app.apply_completion(Completion {
        mutation: false,
        ticket,
        result,
    });
}

#[test]
fn close_flow_closes_only_the_documents_whose_key_is_the_closing_ones() {
    let (mut app, _remote) = app();
    app.transition(0, Transition::Push(document("first")));
    app.transition(0, Transition::Push(document("second")));
    assert_eq!(keys(&app), ["first", "second"]);
    let top = app.surfaces.top().unwrap();
    assert_eq!(top.model.flow_key(), "second");
    let id = top.id;

    app.transition(id, Transition::CloseFlow);
    assert_eq!(keys(&app), ["first"]);
    assert_eq!(app.surfaces.top().unwrap().model.flow_key(), "first");
}

#[test]
fn a_failed_context_read_offers_retry() {
    let (mut app, remote) = app();
    app.dispatch_line(
        "/context",
        &Backend::Attach(&remote),
        &CancellationToken::new(),
    );
    assert_eq!(keys(&app), ["context"]);
    assert!(matches!(commands(&app).as_slice(), [Request::Context]));

    complete(&mut app, 0, Err("context unavailable".into()));
    let view = app.active_view().unwrap();
    assert_eq!(view.error.as_deref(), Some("context unavailable"));
    assert_eq!(
        view.actions,
        [SurfaceAction {
            id: "otto:retry".into(),
            label: "Retry".into(),
            enabled: true,
            reason: None,
            shortcut: None,
        }]
    );
}

#[test]
fn ticks_do_not_refresh_a_surface_that_keeps_the_default() {
    let (mut app, remote) = app();
    app.dispatch_line(
        "/skill",
        &Backend::Attach(&remote),
        &CancellationToken::new(),
    );
    assert!(matches!(
        commands(&app).as_slice(),
        [Request::Management(Management::SkillManager)]
    ));
    complete(
        &mut app,
        0,
        Ok(Reply::Management(ManagementReply::SkillManager(
            SkillManager {
                global_enabled: true,
                skills: Vec::new(),
            },
        ))),
    );
    app.tick_features();
    app.tick_features();
    assert_eq!(commands(&app).len(), 1, "the skill manager is not polled");
}

#[test]
fn ticks_refresh_the_agents_panel_after_each_answer() {
    let (mut app, remote) = app();
    app.dispatch_line(
        "/agents",
        &Backend::Attach(&remote),
        &CancellationToken::new(),
    );
    assert!(matches!(commands(&app).as_slice(), [Request::Agents(_)]));
    complete(
        &mut app,
        0,
        Ok(Reply::Agents(otto_subagent::record::ListResult::default())),
    );
    app.tick_features();
    assert!(matches!(
        commands(&app).as_slice(),
        [Request::Agents(_), Request::Agents(_)]
    ));
}

#[test]
fn a_pending_approval_opens_over_an_ordinary_surface() {
    let (mut app, _remote) = app();
    app.transition(0, Transition::Push(document("panel")));
    app.sync_shared_approval(&[approval("a1")]);
    assert_eq!(keys(&app), ["panel", "approval:a1"]);
}
