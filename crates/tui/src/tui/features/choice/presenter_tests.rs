//! Popup choice lists: surface identity, titles, actions, loading state and
//! the sandbox read-permission confirmation.
use super::{Choice, ChoiceKind};
use crate::tui::backend::{Command, Reply, Request, SessionChoice};
use crate::tui::features::{Presenter, Transition};
use crate::tui::interaction::{Action, Activation, Intent, State};

fn kinds() -> Vec<ChoiceKind> {
    vec![
        ChoiceKind::Resume,
        ChoiceKind::Fork,
        ChoiceKind::Archive,
        ChoiceKind::Delete,
        ChoiceKind::DeleteConfirm("/sessions/s1.jsonl".into()),
        ChoiceKind::Models,
        ChoiceKind::Thinking { model: None },
        ChoiceKind::Network,
        ChoiceKind::Allow("notes".into()),
    ]
}

#[test]
fn each_choice_kind_has_its_surface_key_flow_key_title_and_list_mode() {
    // (key, flow key, title, collection)
    let expected = [
        ("resume", "resume", "Resume session", true),
        ("fork", "fork", "Fork session before a prompt", true),
        ("archive", "archive", "Archive session", true),
        ("delete", "delete", "Delete session", true),
        ("delete", "delete", "Permanently delete session?", false),
        ("model", "model", "Switch model", true),
        // The effort picker opened from /model closes with the model picker.
        ("thinking", "model", "Reasoning effort", true),
        ("sandbox", "sandbox", "Sandbox network", true),
        ("sandbox", "sandbox", "Sandbox read permission", false),
    ];
    for (kind, (key, flow, title, collection)) in kinds().into_iter().zip(expected) {
        let choice = Choice::new(kind, "");
        let view = choice.view();
        assert_eq!(choice.key(), key);
        assert_eq!(choice.flow_key(), flow, "{key}");
        assert_eq!(view.title, title, "{key}");
        assert_eq!(view.collection, collection, "{title}");
    }
    let nested = Choice::new(
        ChoiceKind::Thinking {
            model: Some("acme/model-1".into()),
        },
        "",
    );
    assert_eq!(nested.key(), "thinking");
    assert_eq!(nested.flow_key(), "model");
}

#[test]
fn session_list_is_loading_until_the_sessions_reply_arrives() {
    let mut choice = Choice::new(ChoiceKind::Resume, "");
    assert!(matches!(choice.refresh(), Some(Request::Sessions)));
    let view = choice.view();
    assert!(view.loading);
    assert_eq!(
        view.actions,
        vec![Action {
            id: "apply".into(),
            label: "Use selected".into(),
            enabled: false,
            ..Default::default()
        }]
    );
    choice.receive(Reply::Sessions(vec![SessionChoice {
        value: "/sessions/s1.jsonl".into(),
        label: "First session".into(),
    }]));
    let view = choice.view();
    assert!(!view.loading);
    assert_eq!(view.rows[0].id, "/sessions/s1.jsonl");
    assert_eq!(view.rows[0].cells, ["First session"]);
    assert!(view.actions[0].enabled);
}

#[test]
fn effort_picker_offers_apply_and_a_save_shortcut_for_the_selected_level() {
    let mut choice = Choice::new(ChoiceKind::Thinking { model: None }, "high");
    let view = choice.view();
    assert!(!view.loading);
    assert_eq!(
        view.actions,
        vec![
            Action {
                id: "apply".into(),
                label: "Use selected".into(),
                enabled: true,
                ..Default::default()
            },
            Action {
                id: "save".into(),
                label: "Save as default".into(),
                enabled: true,
                shortcut: Some('s'),
                ..Default::default()
            },
        ]
    );
    let cells: Vec<_> = view.rows.iter().map(|row| row.cells[0].as_str()).collect();
    assert_eq!(cells, ["unset", "low", "medium", "* high", "xhigh", "max"]);

    let mut state = State::new(&view);
    assert_eq!(state.selected_row.as_deref(), Some("high"));
    let activation = state.handle(&view, Intent::Shortcut('s')).unwrap();
    assert!(matches!(
        choice.activate(activation),
        Transition::Request(Request::Command(Command::SetThinking { thinking, save: true }))
            if thinking == "high"
    ));
}

#[test]
fn read_permission_confirmation_resolves_the_path_before_it_can_be_applied() {
    let mut choice = Choice::new(ChoiceKind::Allow("notes".into()), "");
    assert!(matches!(
        choice.refresh(),
        Some(Request::SandboxPath(path)) if path == "notes"
    ));
    let pending = choice.view();
    assert!(pending.loading);
    assert!(!pending.collection);
    assert_eq!(pending.default_action.as_deref(), Some("cancel"));
    assert_eq!(
        pending.actions,
        vec![
            Action {
                id: "cancel".into(),
                label: "Cancel".into(),
                enabled: true,
                ..Default::default()
            },
            Action {
                id: "apply".into(),
                label: "Allow reading (persistent)".into(),
                enabled: false,
                ..Default::default()
            },
        ]
    );

    assert!(matches!(
        choice.receive(Reply::SandboxPath("/work/notes".into())),
        Transition::Stay
    ));
    let view = choice.view();
    assert!(!view.loading);
    assert_eq!(
        view.document,
        "Permanently allow reading: /work/notes\nSaved to read_paths; commands remain sandboxed."
    );
    assert!(view.actions[1].enabled);
    assert!(matches!(
        choice.refresh(),
        Some(Request::SandboxPath(path)) if path == "/work/notes"
    ));

    // The safe default is Cancel; Apply grants the resolved path.
    let mut state = State::new(&view);
    let cancel = state.handle(&view, Intent::Activate).unwrap();
    assert!(matches!(choice.activate(cancel), Transition::Close));
    let apply = Activation::Action {
        id: "apply".into(),
        row: None,
        fields: Default::default(),
    };
    assert!(matches!(
        choice.activate(apply),
        Transition::Request(Request::Command(Command::SandboxAllow(path))) if path == "/work/notes"
    ));
}

#[test]
fn choices_without_a_backend_list_request_nothing() {
    for kind in [
        ChoiceKind::Thinking { model: None },
        ChoiceKind::Network,
        ChoiceKind::DeleteConfirm("/sessions/s1.jsonl".into()),
    ] {
        assert!(Choice::new(kind, "").refresh().is_none());
    }
    assert!(matches!(
        Choice::new(ChoiceKind::Models, "").refresh(),
        Some(Request::Models)
    ));
}
