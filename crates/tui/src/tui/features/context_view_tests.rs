//! The `/context` panel's titles, view frames, section shares and inert inputs,
//! for the `/context` hierarchy and for the F5 Session Inspector projection.

use otto_agent::context_exclusion::{ExcludedItem, ExclusionReason, NotInRequest};
use otto_agent::context_report::{ContextItem, ContextReport, ContextSection, SectionKind};

use super::context::Context;
use super::{Presenter, Transition};
use crate::tui::backend::{Reply, Request};
use crate::tui::interaction::{Action, Activation, View};

fn item(label: &str, tokens: i64, position: Option<u32>) -> ContextItem {
    ContextItem {
        label: label.into(),
        tokens,
        text: format!("text of {label}"),
        position,
        prompt_kind: None,
    }
}

fn section(kind: SectionKind, items: Vec<ContextItem>) -> ContextSection {
    ContextSection {
        kind,
        tokens: items.iter().map(|item| item.tokens).sum(),
        items,
    }
}

/// A projected next request of 40 tokens: system prompt 10, built-in tools 30.
/// No request has been sent.
fn report() -> ContextReport {
    ContextReport {
        model: "m".into(),
        context_window: 0,
        compaction_threshold: 0,
        estimated_total: 500,
        estimate_complete: true,
        reported_input_tokens: None,
        sections: vec![
            section(SectionKind::SystemPrompt, vec![item("Base", 10, Some(0))]),
            section(SectionKind::Tools, vec![item("echo", 30, Some(1))]),
        ],
        last_sent: None,
        not_in_request: None,
    }
}

fn opened(mut context: Context, report: ContextReport) -> Context {
    context.receive(Reply::Context(report));
    context
}

fn act(context: &mut Context, id: &str) -> Transition {
    context.activate(Activation::Action {
        id: id.into(),
        row: None,
        fields: Default::default(),
    })
}

fn search(context: &mut Context, query: &str) {
    context.activate(Activation::Action {
        id: "otto:search".into(),
        row: None,
        fields: [("query".to_owned(), query.to_owned())].into(),
    });
}

/// The cells of the rows that are not cost summary rows.
fn cells(view: &View) -> Vec<Vec<String>> {
    view.rows
        .iter()
        .filter(|row| !row.id.starts_with("cost:"))
        .map(|row| row.cells.clone())
        .collect()
}

fn row(cells: &[&str]) -> Vec<String> {
    cells.iter().map(|cell| (*cell).to_owned()).collect()
}

/// The actions of a report without a sent request.
fn actions(layout: &str) -> Vec<Action> {
    vec![
        Action {
            id: "basis".into(),
            label: "Basis: next request (r)".into(),
            enabled: false,
            reason: Some("No request has been sent yet".into()),
            shortcut: Some('r'),
        },
        Action {
            id: "order".into(),
            label: format!("Layout: {layout} (o)"),
            enabled: true,
            reason: None,
            shortcut: Some('o'),
        },
        Action {
            id: "search".into(),
            label: "Search (/)".into(),
            enabled: true,
            reason: None,
            shortcut: Some('/'),
        },
    ]
}

const ORDER_COLUMNS: [&str; 4] = ["#", "Item", "Tokens", "To end"];
const HIERARCHY_TITLE: &str = "Context m · request section estimate ~40 tokens (not usage)";
const HIERARCHY_NOTICE: &str = "Projected next request · next-turn memory recall unknown · \
     previous-turn memory references and excluded history are not part of the total";

#[test]
fn before_the_report_arrives_the_panel_is_a_loading_collection_that_requests_it() {
    let context = Context::new();
    assert_eq!(context.key(), "context");
    assert_eq!(
        context.view(),
        View {
            collection: true,
            title: "Context".into(),
            description: "Loading context…".into(),
            loading: true,
            ..View::default()
        }
    );
    assert!(matches!(context.refresh(), Some(Request::Context)));
    // The report is taken when the panel opens; reopen /context to refresh.
    let context = opened(Context::new(), report());
    assert!(context.refresh().is_none());
}

#[test]
fn the_grouped_view_frames_the_hierarchy_with_its_columns_description_and_actions() {
    let view = opened(Context::new(), report()).view();
    assert_eq!(view.title, HIERARCHY_TITLE);
    assert_eq!(view.notice.as_deref(), Some(HIERARCHY_NOTICE));
    assert!(view.collection);
    assert!(!view.loading);
    assert_eq!(view.columns, ["Component", "~Tokens", "% request"]);
    assert_eq!(
        view.description,
        "One additive request hierarchy · ▸/▾ Enter expands/collapses · ↗ Enter views detail · \
         references and excluded history are outside total"
    );
    assert_eq!(view.actions, actions("by section"));
    assert_eq!(view.search, None);
}

#[test]
fn the_request_order_view_keeps_the_frame_and_names_its_layout() {
    let mut context = opened(Context::new(), report());
    assert!(matches!(act(&mut context, "order"), Transition::Stay));
    let view = context.view();
    assert_eq!(view.title, HIERARCHY_TITLE);
    assert_eq!(view.notice.as_deref(), Some(HIERARCHY_NOTICE));
    assert!(view.collection);
    assert_eq!(view.columns, ORDER_COLUMNS);
    assert_eq!(
        view.description,
        "Request order · To end: estimated tokens after the item"
    );
    assert_eq!(view.actions, actions("request order"));
    assert_eq!(
        cells(&view),
        [
            row(&["1", "system Base", "10", "30"]),
            row(&["2", "tool echo", "30", "0"]),
        ]
    );
}

#[test]
fn the_search_view_keeps_the_title_notice_and_collection_and_uses_order_columns() {
    let mut context = opened(Context::new(), report());
    act(&mut context, "search");
    search(&mut context, "echo");
    let view = context.view();
    assert_eq!(view.title, HIERARCHY_TITLE);
    assert_eq!(view.notice.as_deref(), Some(HIERARCHY_NOTICE));
    assert!(view.collection);
    assert_eq!(view.columns, ORDER_COLUMNS);
    assert_eq!(view.search.as_deref(), Some("echo"));
    assert_eq!(
        view.description,
        "Search: echo · 1 in the request · 0 not in the next request · Backspace on an empty \
         search leaves it"
    );
    assert_eq!(cells(&view), [row(&["2", "tool echo", "30", "0"])]);
}

#[test]
fn an_action_the_panel_does_not_define_leaves_the_search_unchanged() {
    let mut context = opened(Context::new(), report());
    act(&mut context, "search");
    search(&mut context, "echo");
    let before = context.view();
    assert!(matches!(act(&mut context, "unknown"), Transition::Stay));
    assert_eq!(context.view(), before);
    assert_eq!(context.view().search.as_deref(), Some("echo"));
}

#[test]
fn the_inspector_title_names_the_model_estimate_window_reported_tokens_and_threshold() {
    let mut report = report();
    let title = |report: &ContextReport| {
        opened(Context::for_inspector(), report.clone())
            .view()
            .title
    };
    assert_eq!(title(&report), "Context  m · ~500 tokens (estimate)");

    report.context_window = 1000;
    report.compaction_threshold = 800;
    report.reported_input_tokens = Some(777);
    report.estimated_total = 999;
    assert_eq!(
        title(&report),
        "Context  m · ~999 / 1k tokens (estimate) · last reported 777 · compacts at 800"
    );

    report.estimate_complete = false;
    report.context_window = 0;
    report.compaction_threshold = 0;
    report.reported_input_tokens = None;
    assert_eq!(title(&report), "Context  m · estimate unknown");
}

#[test]
fn the_inspector_section_rows_give_each_section_its_share_of_the_request() {
    let context = opened(Context::for_inspector(), report());
    let view = context.view();
    assert!(view.collection);
    assert!(view.columns.is_empty());
    assert_eq!(
        view.description,
        "Section estimates · not provider usage · Enter expands sections"
    );
    assert_eq!(view.actions, actions("by section"));
    assert_eq!(
        cells(&view),
        [
            row(&["System prompt", "10", "25%"]),
            row(&["Tools (built-in, 1)", "30", "75%"]),
        ]
    );

    // Sections without tokens have no share; there is nothing to divide by.
    let mut empty = report();
    empty.sections = vec![section(
        SectionKind::SystemPrompt,
        vec![item("Base", 0, Some(0))],
    )];
    let view = opened(Context::for_inspector(), empty).view();
    assert_eq!(cells(&view), [row(&["System prompt", "0", "0%"])]);
}

#[test]
fn the_inspector_never_opens_an_unavailable_section_document() {
    let mut report = report();
    report.sections[0].items.clear();
    report.sections[0].tokens = 12;
    let id = serde_json::to_string(&("unavailable", 0_usize, None::<usize>)).unwrap();

    let mut inspector = opened(Context::for_inspector(), report.clone());
    assert!(matches!(
        inspector.activate(Activation::Open(id.clone())),
        Transition::Stay
    ));

    let mut context = opened(Context::new(), report);
    let Transition::Push(document) = context.activate(Activation::Open(id.clone())) else {
        panic!("/context opens the unavailable section's explanation");
    };
    assert_eq!(document.key(), format!("context:{id}"));
    let view = document.view();
    assert_eq!(view.title, "Content unavailable");
    assert_eq!(
        view.document,
        "What: System prompt\nWhy: this request section is present, but its original content is \
         unavailable in the report.\nTokens: ~12 for the section (estimate, not provider usage).\
         \n\nOriginal body / schema unavailable; no content has been inferred."
    );
}

fn excluded(carried: u32) -> NotInRequest {
    NotInRequest {
        items: vec![ExcludedItem {
            label: "session #2 assistant".into(),
            tokens: 40,
            reason: ExclusionReason::Summarized,
            text: Some("an older answer".into()),
        }],
        carried_user_messages: carried,
    }
}

#[test]
fn the_excluded_section_detail_counts_carried_user_messages_only_when_there_are_any() {
    const BASE: &str = "Session messages whose text is not in the next request. Compared with \
         the next request, not with the last sent one.";
    for (carried, expected) in [
        (0, BASE.to_owned()),
        (
            2,
            format!(
                "{BASE} 2 summarized user messages are not listed: their full text is in the \
                 compaction summary, which the next request contains."
            ),
        ),
    ] {
        let mut report = report();
        report.not_in_request = Some(excluded(carried));
        let view = opened(Context::for_inspector(), report).view();
        let section = view
            .rows
            .iter()
            .find(|row| row.cells[0] == "Not in next request (1)")
            .expect("the excluded section row");
        assert_eq!(section.cells, row(&["Not in next request (1)", "40", "—"]));
        assert_eq!(section.detail, expected, "carried={carried}");
    }
}
