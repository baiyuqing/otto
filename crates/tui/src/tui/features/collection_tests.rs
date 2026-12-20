//! The `/agents` panel and its task detail document.

use std::collections::BTreeMap;

use otto_core::model::{Block, BlockType, Message, Role};
use otto_subagent::record::{ListQuery, ListResult, TaskRow};

use super::collection::Agents;
use super::{Presenter, Transition};
use crate::tui::backend::{Reply, Request};
use crate::tui::interaction::{Action, Activation, Row, View};

const WORKSPACE: &str = "/work/project";
const STARTED: &str = "2026-01-02T03:04:05Z";
const COLUMNS: [&str; 10] = [
    "Status",
    "Agent",
    "Description",
    "Workspace",
    "Parent",
    "Created",
    "Duration",
    "Steps",
    "Calls",
    "Tokens",
];

/// A finished task with no agent name and no description.
fn task(parent: &str, id: &str, finished_at: &str) -> TaskRow {
    TaskRow {
        parent_session: parent.into(),
        task_id: id.into(),
        workspace: WORKSPACE.into(),
        model: "test-model".into(),
        prompt: "  Summarize\n the   release notes  ".into(),
        status: "succeeded".into(),
        created_at: STARTED.into(),
        started_at: STARTED.into(),
        finished_at: finished_at.into(),
        steps: 3,
        tool_calls: 2,
        input_tokens: 40,
        output_tokens: 2,
        result: "release notes summarized".into(),
        ..TaskRow::default()
    }
}

/// Three tasks: 45 s, 60 s and 125 s long. The first and the third share a
/// task id, the first and the second share a parent session.
fn tasks() -> Vec<TaskRow> {
    vec![
        task("parent-session-1", "task-7", "2026-01-02T03:04:50Z"),
        TaskRow {
            agent: "reviewer".into(),
            description: "Review the diff".into(),
            ..task("parent-session-1", "task-8", "2026-01-02T03:05:05Z")
        },
        task("parent-session-2", "task-7", "2026-01-02T03:06:10Z"),
    ]
}

fn row_id(parent: &str, task: &str) -> String {
    serde_json::to_string(&(parent, task)).unwrap()
}

fn agents_with(tasks: Vec<TaskRow>) -> Agents {
    let mut agents = Agents::new(WORKSPACE.into());
    agents.receive(Reply::Agents(ListResult {
        tasks,
        next_before: String::new(),
    }));
    agents
}

fn action(id: &str) -> Activation {
    Activation::Action {
        id: id.into(),
        row: None,
        fields: BTreeMap::new(),
    }
}

type QueryFields<'a> = (
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    Option<u32>,
    Option<&'a str>,
);

/// (status, workspace, parent_session, limit, before)
fn fields(query: &ListQuery) -> QueryFields<'_> {
    (
        query.status.as_deref(),
        query.workspace.as_deref(),
        query.parent_session.as_deref(),
        query.limit,
        query.before.as_deref(),
    )
}

fn refreshed(agents: &Agents) -> ListQuery {
    match agents.refresh() {
        Some(Request::Agents(query)) => query,
        other => panic!("expected a task list query, got {other:?}"),
    }
}

fn requested(transition: Transition) -> ListQuery {
    match transition {
        Transition::Request(Request::Agents(query)) => query,
        _ => panic!("expected a task list request"),
    }
}

fn actions(status: &str, scope: &str) -> Vec<Action> {
    vec![
        Action {
            id: "status".into(),
            label: format!("Status: {status}"),
            enabled: true,
            reason: None,
            shortcut: Some('s'),
        },
        Action {
            id: "workspace".into(),
            label: format!("Workspace: {scope}"),
            enabled: true,
            reason: None,
            shortcut: Some('w'),
        },
    ]
}

#[test]
fn the_agents_panel_starts_loading_every_status_of_this_workspace_and_polls() {
    let agents = Agents::new(WORKSPACE.into());
    assert_eq!(agents.key(), "agents");
    assert!(agents.periodic(), "the panel re-reads tasks.db while open");
    assert_eq!(
        agents.view(),
        View {
            collection: true,
            title: "Agents  status:all · this workspace".into(),
            columns: COLUMNS.map(str::to_owned).to_vec(),
            loading: true,
            actions: actions("all", "this workspace"),
            ..View::default()
        }
    );
    assert_eq!(
        fields(&refreshed(&agents)),
        (None, Some(WORKSPACE), None, None, None)
    );
}

#[test]
fn the_status_action_cycles_the_documented_filters_and_requests_each_one() {
    let mut agents = agents_with(Vec::new());
    for status in [
        "queued",
        "running",
        "succeeded",
        "failed",
        "canceled",
        "interrupted",
    ] {
        let query = requested(agents.activate(action("status")));
        assert_eq!(
            fields(&query),
            (Some(status), Some(WORKSPACE), None, None, None)
        );
        assert_eq!(fields(&refreshed(&agents)), fields(&query));
        let view = agents.view();
        assert_eq!(
            view.title,
            format!("Agents  status:{status} · this workspace")
        );
        assert_eq!(view.actions, actions(status, "this workspace"));
        assert!(view.loading, "a new filter loads again");
    }
    let query = requested(agents.activate(action("status")));
    assert_eq!(fields(&query), (None, Some(WORKSPACE), None, None, None));
    assert_eq!(agents.view().title, "Agents  status:all · this workspace");
}

#[test]
fn the_workspace_action_toggles_between_this_workspace_and_all_workspaces() {
    let mut agents = agents_with(Vec::new());
    let query = requested(agents.activate(action("workspace")));
    assert_eq!(fields(&query), (None, None, None, None, None));
    let view = agents.view();
    assert_eq!(view.title, "Agents  status:all · all workspaces");
    assert_eq!(view.actions, actions("all", "all workspaces"));
    assert!(view.loading);
    assert_eq!(fields(&refreshed(&agents)), (None, None, None, None, None));

    let query = requested(agents.activate(action("workspace")));
    assert_eq!(fields(&query), (None, Some(WORKSPACE), None, None, None));
    assert_eq!(agents.view().title, "Agents  status:all · this workspace");
}

#[test]
fn an_action_the_panel_does_not_define_changes_nothing() {
    let mut agents = agents_with(Vec::new());
    assert!(matches!(agents.activate(action("other")), Transition::Stay));
    assert!(matches!(
        agents.activate(Activation::Back),
        Transition::Stay
    ));
    assert_eq!(
        fields(&refreshed(&agents)),
        (None, Some(WORKSPACE), None, None, None)
    );
    let view = agents.view();
    assert_eq!(
        view.title,
        "Agents  status:all · this workspace · no recorded tasks"
    );
    assert!(!view.loading);
}

#[test]
fn an_empty_answer_says_there_are_no_recorded_tasks_once_loading_ends() {
    let mut agents = Agents::new(WORKSPACE.into());
    assert_eq!(agents.view().title, "Agents  status:all · this workspace");
    agents.receive(Reply::Agents(ListResult::default()));
    let view = agents.view();
    assert_eq!(
        view.title,
        "Agents  status:all · this workspace · no recorded tasks"
    );
    assert!(!view.loading);
    assert!(view.rows.is_empty());
}

#[test]
fn task_rows_show_the_documented_columns_with_duration_and_token_sums() {
    let view = agents_with(tasks()).view();
    assert_eq!(view.title, "Agents  status:all · this workspace");
    assert!(!view.loading);
    assert!(view.collection);
    assert_eq!(view.columns, COLUMNS);
    let detail = |parent: &str, id: &str, finished: &str, description: &str| {
        format!(
            "Task: {id}\nStatus: succeeded\nWorkspace: {WORKSPACE}\nParent: {parent}\nCreated: {STARTED}\n\
             Started: {STARTED}\nFinished: {finished}\nSteps: 3 · Calls: 2 · Tokens: 42\n\n{description}"
        )
    };
    let cells = |agent: &str, description: &str, duration: &str, parent: &str| {
        [
            "succeeded",
            agent,
            description,
            "project",
            parent,
            "2026-01-02T03:04",
            duration,
            "3",
            "2",
            "42",
        ]
        .map(str::to_owned)
        .to_vec()
    };
    assert_eq!(
        view.rows,
        [
            Row {
                id: row_id("parent-session-1", "task-7"),
                cells: cells("default", "Summarize the release notes", "45s", "parent-s"),
                detail: detail("parent-session-1", "task-7", "2026-01-02T03:04:50Z", ""),
            },
            Row {
                id: row_id("parent-session-1", "task-8"),
                cells: cells("reviewer", "Review the diff", "1m0s", "parent-s"),
                detail: detail(
                    "parent-session-1",
                    "task-8",
                    "2026-01-02T03:05:05Z",
                    "Review the diff",
                ),
            },
            Row {
                id: row_id("parent-session-2", "task-7"),
                cells: cells("default", "Summarize the release notes", "2m5s", "parent-s"),
                detail: detail("parent-session-2", "task-7", "2026-01-02T03:06:10Z", ""),
            },
        ]
    );
}

#[test]
fn enter_opens_the_row_with_the_same_parent_and_task_id_only() {
    let mut agents = agents_with(tasks());
    for (parent, task, title) in [
        ("parent-session-1", "task-8", "Agent task-8 · succeeded"),
        ("parent-session-2", "task-7", "Agent task-7 · succeeded"),
        ("parent-session-1", "task-7", "Agent task-7 · succeeded"),
    ] {
        let Transition::Push(detail) = agents.activate(Activation::Open(row_id(parent, task)))
        else {
            panic!("Enter on {parent}/{task} opens its detail");
        };
        assert_eq!(detail.key(), format!("agent:{parent}:{task}"));
        assert_eq!(detail.view().title, title);
    }
    for id in [row_id("parent-session-2", "task-8"), "not json".to_owned()] {
        assert!(
            matches!(
                agents.activate(Activation::Open(id.clone())),
                Transition::Stay
            ),
            "{id} names no row"
        );
    }
}

fn header(finished: &str) -> String {
    format!(
        "Status: succeeded\nAgent: reviewer\nWorkspace: {WORKSPACE}\nModel: test-model\nCreated: {STARTED}\n\
         Started: {STARTED}\nFinished: {finished}\nSteps: 3 · Calls: 2 · Tokens: 42\n\nDescription\n\
         Review the diff\n\nPrompt\n  Summarize\n the   release notes  \n\nResult\nrelease notes summarized\n\n\
         Error\n\n\nTranscript\n"
    )
}

fn text(role: Role, text: &str) -> Message {
    Message {
        role,
        blocks: vec![Block::text(text)],
        ..Message::default()
    }
}

/// One message of every transcript entry kind the document labels.
fn history() -> Vec<Message> {
    vec![
        text(Role::User, "check the build"),
        Message {
            role: Role::Assistant,
            blocks: vec![
                Block::reasoning("compare logs"),
                Block::text("running tests"),
            ],
            ..Message::default()
        },
        Message {
            role: Role::Assistant,
            blocks: vec![Block {
                block_type: BlockType::ToolCall,
                tool_call_id: "call-1".into(),
                tool_name: "bash".into(),
                arguments: Some(
                    serde_json::value::RawValue::from_string("\"cargo test\"".into()).unwrap(),
                ),
                ..Block::default()
            }],
            ..Message::default()
        },
        Message {
            role: Role::Tool,
            blocks: vec![Block {
                block_type: BlockType::ToolResult,
                tool_call_id: "call-1".into(),
                tool_name: "bash".into(),
                text: "ok".into(),
                ..Block::default()
            }],
            ..Message::default()
        },
        Message {
            context_type: otto_transcript::COMPACTION_CONTEXT_TYPE.into(),
            display: true,
            ..text(Role::Context, "[Compaction summary]\nearlier work")
        },
        text(Role::Other("error".into()), "provider failed"),
        text(Role::Other("note".into()), "system note"),
    ]
}

#[test]
fn the_task_detail_loads_its_record_and_labels_every_transcript_entry() {
    let row = tasks().remove(1);
    let mut agents = agents_with(tasks());
    let Transition::Push(mut detail) =
        agents.activate(Activation::Open(row_id("parent-session-1", "task-8")))
    else {
        panic!("Enter opens the task detail");
    };
    assert_eq!(detail.key(), "agent:parent-session-1:task-8");
    assert!(
        detail.periodic(),
        "the detail re-reads its record while open"
    );
    match detail.refresh() {
        Some(Request::AgentDetail { parent, id }) => {
            assert_eq!(
                (parent.as_str(), id.as_str()),
                ("parent-session-1", "task-8")
            )
        }
        other => panic!("expected the task detail request, got {other:?}"),
    }
    let finished = "2026-01-02T03:05:05Z";
    assert_eq!(
        detail.view(),
        View {
            title: "Agent task-8 · succeeded".into(),
            document: format!("{}Transcript unavailable\n", header(finished)),
            loading: true,
            ..View::default()
        }
    );

    assert!(matches!(
        detail.receive(Reply::AgentDetail {
            row: row.clone(),
            history: history(),
            missing: false,
        }),
        Transition::Stay
    ));
    let transcript = concat!(
        "\nUser\ncheck the build\n",
        "\nReasoning\ncompare logs\n",
        "\nAssistant\nrunning tests\n",
        "\nTool\n\nTool: bash\nArguments: cargo test\nOutput: ok\n",
        "\nContext checkpoint\nearlier work\n",
        "\nError\nprovider failed\n",
        "\nNotice\nsystem note\n",
    );
    assert_eq!(
        detail.view(),
        View {
            title: "Agent task-8 · succeeded".into(),
            document: format!("{}{transcript}", header(finished)),
            loading: false,
            ..View::default()
        }
    );

    detail.receive(Reply::AgentDetail {
        row,
        history: Vec::new(),
        missing: false,
    });
    assert_eq!(
        detail.view().document,
        format!("{}No transcript entries\n", header(finished))
    );
    assert_eq!(detail.key(), "agent:parent-session-1:task-8");
}
