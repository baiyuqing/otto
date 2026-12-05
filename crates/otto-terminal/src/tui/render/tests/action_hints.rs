//! Display guidance follows the existing local/attached routes without changing them.
use super::*;
use crate::tui::backend::{Completion, Reply};
use crate::tui::features::{Approval, Presenter};
use crate::tui::input::{hints, surface_intent};
use crate::tui::interaction::{Activation, Intent, State};
use crossterm::event::{KeyEvent, KeyModifiers};
use otto_core::agent::steering::{Message, Status};

#[tokio::test]
async fn composer_action_hints_fit_80x24_local_and_attached() {
    for attached in [false, true] {
        let (_workspace, _sessions, mut app) = app_fixture().await;
        app.attached = attached;
        assert!(rendered(&mut app, 80, 24).contains("Enter no action · Esc no action"));
        app.composer.set_input("hello");
        assert!(rendered(&mut app, 80, 24).contains("Enter sends · Esc no action"));
        app.start_turn();
        let enter = if attached {
            "Enter sends guidance"
        } else {
            "Enter queues next turn"
        };
        assert!(rendered(&mut app, 80, 24).contains(&format!("{enter} · Esc cancels turn")));
        let ticket = app.refresh_steering();
        app.apply_completion(Completion {
            ticket,
            mutation: true,
            result: Ok(Reply::Steering(vec![Message {
                id: 1,
                input_provenance: None,
                input_id: "input-1".into(),
                text: "guidance".into(),
                status: Status::Queued,
            }])),
        });
        let screen = rendered(&mut app, 80, 24);
        assert!(
            screen.contains(&format!("{enter} · Esc delivers guidance now")),
            "{screen}"
        );
        assert!(screen.contains("Ctrl+U recall to edit"));
        app.composer.set_input("/help");
        assert!(
            rendered(&mut app, 80, 24).contains("Enter runs command · Esc delivers guidance now")
        );
    }
}

#[tokio::test]
async fn composer_action_hints_distinguish_attached_blocked_draft() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    app.composer.set_input("hello");
    app.queued_input.queue("earlier".into(), None);
    assert!(rendered(&mut app, 80, 24).contains("Enter queues next turn · Esc no action"));
    app.attached = true;
    assert!(rendered(&mut app, 80, 24).contains("Enter keeps draft · Esc no action"));
}

#[test]
fn approval_action_hints_follow_selected_action_and_escape_route() {
    for source in ["conversation", "memory"] {
        let mut request = approval();
        request.subject.source = source.into();
        let view = Approval::shared(&request).view();
        let mut state = State::new(&view);
        state.reconcile(&view);
        for (id, label) in [
            (
                "allow",
                if source == "memory" {
                    "Accept"
                } else {
                    "Approve"
                },
            ),
            ("deny", if source == "memory" { "Reject" } else { "Deny" }),
        ] {
            state.selected_action = Some(id.into());
            assert!(
                hints(&view, &state).contains(&format!("Enter {label} · Esc hides; still pending"))
            );
            let intent =
                surface_intent(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &state).unwrap();
            assert!(
                matches!(state.handle(&view, intent), Some(Activation::Action { id: actual, .. }) if actual == id)
            );
        }
        assert_eq!(
            surface_intent(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &state),
            Some(Intent::Back)
        );
        assert_eq!(state.handle(&view, Intent::Back), Some(Activation::Back));
        state.pending = true;
        assert!(hints(&view, &state).starts_with("Enter no action"));
        request.state = otto_core::approval::State::Approved;
        let resolved = Approval::shared(&request).view();
        state.reconcile(&resolved);
        assert_eq!(hints(&resolved, &state), "Enter no action · Esc closes");
    }
}

#[tokio::test]
async fn approval_action_hints_render_at_80x24() {
    let (_workspace, _sessions, mut app) = app_fixture().await;
    let model = Approval::shared(&approval());
    let view = model.view();
    app.surfaces.push(Box::new(model), &view);
    let screen = rendered(&mut app, 80, 24);
    assert!(
        screen.contains("Enter Approve · Esc hides; still pending"),
        "{screen}"
    );
    app.surfaces.top_mut().unwrap().state.selected_action = Some("deny".into());
    assert!(rendered(&mut app, 80, 24).contains("Enter Deny · Esc hides; still pending"));
}
