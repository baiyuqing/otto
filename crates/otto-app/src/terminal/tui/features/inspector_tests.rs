use super::{Inspector, Presenter, Transition};
use crate::terminal::tui::{backend::Reply, interaction::Activation};
use otto_core::agent::context_report::{
    ContextItem, ContextReport, ContextSection, SectionKind, SentRequest,
};

fn action(inspector: &mut Inspector, id: &str) {
    inspector.activate(Activation::Action {
        id: id.into(),
        row: None,
        fields: Default::default(),
    });
}

#[test]
fn inspector_reuses_context_basis_search_and_full_preview() {
    let section = |label: &str, text: &str, tokens| ContextSection {
        kind: SectionKind::Messages,
        tokens,
        items: vec![ContextItem {
            label: label.into(),
            text: text.into(),
            tokens,
            position: Some(0),
            prompt_kind: None,
        }],
    };
    let mut inspector = Inspector::new(&[]);
    inspector.receive(Reply::Context(ContextReport {
        model: "synthetic".into(),
        context_window: 1000,
        compaction_threshold: 800,
        estimated_total: 10,
        estimate_complete: true,
        reported_input_tokens: None,
        sections: vec![section("Next", "next body", 10)],
        last_sent: Some(SentRequest {
            sent_at: 1_700_000_000_000,
            sections: vec![section("Sent", "full sent body", 20)],
        }),
        not_in_request: None,
    }));
    assert_eq!(inspector.view().inspector.unwrap().segments[0].1, 20);
    action(&mut inspector, "order");
    let sent = inspector.view();
    assert_eq!(sent.rows[0].detail, "full sent body");
    assert!(matches!(
        inspector.activate(Activation::Open(sent.rows[0].id.clone())),
        Transition::Push(_)
    ));
    action(&mut inspector, "basis");
    assert_eq!(inspector.view().inspector.unwrap().segments[0].1, 10);
    action(&mut inspector, "search");
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("query".into(), "next body".into());
    inspector.activate(Activation::Action {
        id: "otto:search".into(),
        row: None,
        fields,
    });
    assert_eq!(inspector.view().rows[0].detail, "next body");
    action(&mut inspector, "inspector:tab");
    assert!(inspector.view().inspector.unwrap().timeline);
    action(&mut inspector, "inspector:tab");
    assert_eq!(inspector.view().search.as_deref(), Some("next body"));
}
