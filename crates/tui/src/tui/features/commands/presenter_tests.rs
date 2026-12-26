//! Slash-command argument forms (docs/manual/slash-commands.md) and the
//! result panels that the catalog opens for them.
use super::{Catalog, Rename, Transition};
use crate::tui::backend::{Command, Reply, Request};
use crate::tui::features::Presenter;
use crate::tui::interaction::{Action, Activation};
use otto_controller::Info;
use otto_controller::management::{Reply as Managed, Request as Asked};
use otto_sandbox::info::{SandboxInfo, SandboxNetwork, SandboxReason};

fn open(line: &str, info: &Info) -> Result<Transition, String> {
    Catalog::default().open(line, info, false)
}

/// The surface a command pushes; panics on any other transition.
fn pushed(line: &str, info: &Info) -> Box<dyn Presenter> {
    match open(line, info) {
        Ok(Transition::Push(presenter)) => presenter,
        Ok(_) => panic!("{line}: expected a pushed surface"),
        Err(error) => panic!("{line}: {error}"),
    }
}

/// The result panel a command pushes, with the request it starts.
fn started(line: &str) -> (Box<dyn Presenter>, Request) {
    let mut presenter = pushed(line, &Info::default());
    let request = presenter
        .start()
        .unwrap_or_else(|| panic!("{line}: no request"));
    (presenter, request)
}

#[test]
fn thinking_accepts_an_optional_level_and_save_flag() {
    let info = Info {
        thinking: "medium".into(),
        ..Info::default()
    };
    let picker = pushed("/thinking", &info);
    assert_eq!(picker.key(), "thinking");
    assert_eq!(picker.view().default_row.as_deref(), Some("medium"));

    let (panel, request) = started("/thinking high");
    assert_eq!(panel.key(), "command:Reasoning effort");
    assert!(matches!(
        request,
        Request::Command(Command::SetThinking { thinking, save: false }) if thinking == "high"
    ));
    let (_, request) = started("/thinking high --save");
    assert!(matches!(
        request,
        Request::Command(Command::SetThinking { thinking, save: true }) if thinking == "high"
    ));

    for line in [
        "/thinking --save",
        "/thinking --save --save",
        "/thinking high low",
    ] {
        assert_eq!(
            open(line, &info).err().as_deref(),
            Some("usage: /thinking [LEVEL] [--save]"),
            "{line}"
        );
    }
}

#[test]
fn approve_opens_the_collection_or_grants_one_exact_request() {
    let collection = pushed("/approve", &Info::default());
    assert_eq!(collection.key(), "approvals");

    let (panel, request) = started("/approve req-1");
    assert_eq!(panel.key(), "command:Approve request");
    assert!(matches!(
        request,
        Request::Command(Command::Approve(id)) if id == "req-1"
    ));

    let (panel, request) = started("/approve req-1 always");
    assert_eq!(panel.key(), "command:Approve persistent request");
    assert!(matches!(
        request,
        Request::Command(Command::ApproveAlways(id)) if id == "req-1"
    ));

    assert_eq!(
        open("/approve req-1 once", &Info::default())
            .err()
            .as_deref(),
        Some("usage: /approve [<id> [always]]")
    );
}

#[test]
fn delete_takes_no_arguments_and_opens_the_confirmation_picker() {
    let picker = pushed("/delete", &Info::default());
    assert_eq!(picker.key(), "delete");
    assert_eq!(picker.view().title, "Delete session");
    assert_eq!(
        open("/delete /sessions/s1.jsonl", &Info::default())
            .err()
            .as_deref(),
        Some("Use /delete and select a session to confirm permanent deletion")
    );
}

const SANDBOX_USAGE: &str = "usage: /sandbox [reload|allow <path>|network [allow|deny]|exclude <entry>|grants|revoke <session|always> HOST:PORT]";

#[test]
fn network_grant_commands_are_local_and_exact() {
    assert!(matches!(
        started("/sandbox grants").1,
        Request::Command(Command::NetworkGrants)
    ));
    for scope in ["always", "session"] {
        let line = format!("/sandbox revoke {scope} api.example:443");
        assert!(
            matches!(started(&line).1, Request::Command(Command::RevokeNetworkGrant {scope: actual, destination})
            if actual == scope && destination == "api.example:443")
        );
        assert!(
            Catalog::default()
                .open(&line, &Info::default(), true)
                .is_err()
        );
    }
    for line in [
        "/sandbox revoke session *.example:443",
        "/sandbox revoke always api.example",
        "/sandbox revoke admin api.example:443",
    ] {
        assert!(open(line, &Info::default()).is_err());
    }
}

#[test]
fn sandbox_subcommands_require_their_arguments() {
    let (panel, request) = started("/sandbox reload");
    assert_eq!(panel.key(), "command:Reload sandbox");
    assert!(matches!(request, Request::Command(Command::SandboxReload)));

    let allow = pushed("/sandbox allow notes", &Info::default());
    assert_eq!(allow.view().title, "Sandbox read permission");
    assert!(matches!(
        allow.refresh(),
        Some(Request::SandboxPath(path)) if path == "notes"
    ));

    for line in ["/sandbox allow", "/sandbox exclude", "/sandbox reload now"] {
        assert_eq!(
            open(line, &Info::default()).err().as_deref(),
            Some(SANDBOX_USAGE),
            "{line}"
        );
    }
}

#[test]
fn sandbox_network_picker_preselects_the_current_mode() {
    for (network, current) in [
        (SandboxNetwork::Allowed, "allow"),
        (SandboxNetwork::Denied, "deny"),
        (SandboxNetwork::Unconfined, "deny"),
    ] {
        let info = Info {
            sandbox: otto_assembly::fixtures::seatbelt_info(network),
            ..Info::default()
        };
        let picker = pushed("/sandbox network", &info);
        assert_eq!(picker.key(), "sandbox");
        let view = picker.view();
        assert_eq!(view.title, "Sandbox network");
        assert_eq!(view.default_row.as_deref(), Some(current), "{network:?}");
    }
}

fn sandbox_document(sandbox: SandboxInfo) -> String {
    let info = Info {
        sandbox,
        ..Info::default()
    };
    pushed("/sandbox", &info).view().document
}

#[test]
fn sandbox_document_names_a_reported_failure_cause_and_never_invents_one() {
    let unavailable = "bash disabled · sandbox unavailable\n\
                       No Bash commands can run; file tools have their own workspace boundary.";
    // An older server reports only that the sandbox is unavailable.
    assert_eq!(
        sandbox_document(SandboxInfo::unavailable(SandboxReason::None)),
        unavailable
    );
    assert_eq!(
        sandbox_document(SandboxInfo::unavailable(SandboxReason::SeatbeltMissing)),
        format!("{unavailable}\nReason: seatbelt-missing")
    );
}

#[test]
fn read_only_queries_can_be_retried_but_commands_cannot() {
    let mut tasks = pushed("/task", &Info::default());
    assert!(matches!(
        tasks.retry(),
        Some(Request::Management(Asked::Tasks))
    ));
    assert!(matches!(
        tasks.start(),
        Some(Request::Management(Asked::Tasks))
    ));
    assert!(tasks.start().is_none());
    // A retry after the first request was taken still re-reads.
    assert!(matches!(
        tasks.retry(),
        Some(Request::Management(Asked::Tasks))
    ));

    for line in ["/new", "/task cancel t1", "/sandbox reload"] {
        let mut panel = pushed(line, &Info::default());
        assert!(panel.retry().is_none(), "{line}");
        assert!(matches!(panel.start(), Some(Request::Command(_))), "{line}");
    }
}

fn operation(message: &str) -> Reply {
    Reply::Operation {
        message: message.into(),
        info: Info::default(),
        history: None,
        prompt: None,
    }
}

#[test]
fn result_panel_shows_loading_then_the_reply_text() {
    let mut panel = pushed("/sandbox reload", &Info::default());
    let view = panel.view();
    assert_eq!(view.title, "Reload sandbox");
    assert!(view.loading);
    assert_eq!(view.document, "");

    assert!(matches!(
        panel.receive(operation("Sandbox reloaded.")),
        Transition::Stay
    ));
    let view = panel.view();
    assert_eq!(view.title, "Reload sandbox");
    assert!(!view.loading);
    assert_eq!(view.document, "Sandbox reloaded.");

    let mut tasks = pushed("/task", &Info::default());
    tasks.receive(Reply::Management(Managed::Tasks(Vec::new())));
    assert_eq!(tasks.view().document, "No tasks.");

    // A reply the panel does not present still ends loading.
    let mut other = pushed("/task", &Info::default());
    other.receive(Reply::Sessions(Vec::new()));
    assert!(!other.view().loading);
    assert_eq!(other.view().document, "");
}

#[test]
fn result_panel_formats_an_agent_detail_reply() {
    let row = otto_subagent::record::TaskRow {
        description: "Summarize notes".into(),
        status: "completed".into(),
        result: "three notes".into(),
        error: "none".into(),
        ..Default::default()
    };
    let mut panel = pushed("/task", &Info::default());
    panel.receive(Reply::AgentDetail {
        row: row.clone(),
        history: Vec::new(),
        missing: true,
    });
    assert_eq!(
        panel.view().document,
        "Summarize notes\nStatus: completed\nResult: three notes\nError: none\nTranscript unavailable"
    );

    panel.receive(Reply::AgentDetail {
        row,
        history: vec![otto_assembly::fixtures::user("read the notes")],
        missing: false,
    });
    assert_eq!(
        panel.view().document,
        "Summarize notes\nStatus: completed\nResult: three notes\nError: none\nread the notes\n"
    );
}

#[test]
fn rename_form_submits_the_typed_name_and_closes_on_reply() {
    let mut rename = Rename;
    assert_eq!(rename.key(), "rename");
    assert_eq!(
        rename.view().actions,
        vec![Action {
            id: "save".into(),
            label: "Rename".into(),
            enabled: true,
            ..Default::default()
        }]
    );
    let fields = [("name".to_string(), "release notes".to_string())].into();
    assert!(matches!(
        rename.activate(Activation::Action {
            id: "save".into(),
            row: None,
            fields,
        }),
        Transition::Request(Request::Command(Command::Rename(name))) if name == "release notes"
    ));
    assert!(matches!(
        rename.receive(operation("Renamed.")),
        Transition::Close
    ));
}
