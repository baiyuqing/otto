//! `from_history`: message timestamps, tool-result pairing by call id, and
//! which reasoning and image blocks reach the display.

use super::*;

fn history(json: &str) -> Vec<Item> {
    from_history(json).expect("history decodes")
}

fn tool_item(
    id: &str,
    args: &str,
    result: Option<&str>,
    is_error: Option<bool>,
    created_at: &str,
) -> Item {
    Item::Tool {
        id: id.into(),
        name: "read".into(),
        args: args.into(),
        result: result.map(str::to_string),
        is_error,
        operation_id: None,
        disposition: None,
        effect_certainty: None,
        stop_reason: None,
        created_at: created_at.into(),
    }
}

#[test]
fn every_item_carries_the_created_at_of_its_message() {
    let items = history(concat!(
        r#"[{"role":"user","created_at":"2026-03-04T05:06:07Z","blocks":["#,
        r#"{"type":"text","text":"show the notes"},"#,
        r#"{"type":"image","data":"iVBORw0KGgo=","mime_type":"image/png"}]},"#,
        r#"{"role":"assistant","created_at":"2026-03-04T05:06:09.250Z","blocks":["#,
        r#"{"type":"reasoning","text":"open the file"},"#,
        r#"{"type":"text","text":"Reading it."},"#,
        r#"{"type":"tool_call","tool_call_id":"c1","tool_name":"read","arguments":{"path":"notes.md"}}]}]"#,
    ));
    let user_time = "2026-03-04T05:06:07Z";
    let assistant_time = "2026-03-04T05:06:09.250Z";
    assert_eq!(
        items,
        vec![
            Item::User {
                text: "show the notes".into(),
                created_at: user_time.into(),
            },
            Item::Image {
                data: "iVBORw0KGgo=".into(),
                mime_type: "image/png".into(),
                created_at: user_time.into(),
            },
            Item::Reasoning {
                text: "open the file".into(),
                created_at: assistant_time.into(),
            },
            Item::Assistant {
                text: "Reading it.".into(),
                created_at: assistant_time.into(),
            },
            tool_item(
                "c1",
                "{\n  \"path\": \"notes.md\"\n}",
                None,
                None,
                assistant_time
            ),
        ]
    );
}

#[test]
fn an_empty_or_zero_created_at_renders_without_a_timestamp() {
    // `otto_core::model::zero_time` (0001-01-01T00:00:00 UTC) marks an unset
    // time; the display omits it like an absent one. Here it is written with
    // the `+00:00` offset.
    for created_at in ["", "0001-01-01T00:00:00+00:00"] {
        let items = history(&format!(
            r#"[{{"role":"assistant","created_at":"{created_at}","blocks":[{{"type":"text","text":"ok"}}]}}]"#
        ));
        assert_eq!(
            serde_json::to_string(&items).expect("items encode"),
            r#"[{"kind":"assistant","text":"ok"}]"#,
            "created_at {created_at:?}"
        );
    }
}

#[test]
fn tool_results_attach_to_the_call_with_the_same_id_in_any_order() {
    let items = history(concat!(
        r#"[{"role":"assistant","blocks":["#,
        r#"{"type":"tool_call","tool_call_id":"c1","tool_name":"read","arguments":{"path":"a.md"}},"#,
        r#"{"type":"tool_call","tool_call_id":"c2","tool_name":"read","arguments":{"path":"b.md"}}]},"#,
        r#"{"role":"tool","blocks":["#,
        r#"{"type":"tool_result","tool_call_id":"c2","tool_name":"read","text":"bee"},"#,
        r#"{"type":"tool_result","tool_call_id":"c1","tool_name":"read","text":"missing","is_error":true}]}]"#,
    ));
    assert_eq!(
        items,
        vec![
            tool_item(
                "c1",
                "{\n  \"path\": \"a.md\"\n}",
                Some("missing"),
                Some(true),
                ""
            ),
            tool_item(
                "c2",
                "{\n  \"path\": \"b.md\"\n}",
                Some("bee"),
                Some(false),
                ""
            ),
        ]
    );
}

#[test]
fn only_non_empty_assistant_reasoning_is_displayed() {
    let items = history(concat!(
        r#"[{"role":"user","blocks":[{"type":"reasoning","text":"not model output"},{"type":"text","text":"hi"}]},"#,
        r#"{"role":"assistant","blocks":[{"type":"reasoning","text":""},{"type":"text","text":"ok"}]}]"#,
    ));
    assert_eq!(
        serde_json::to_string(&items).expect("items encode"),
        r#"[{"kind":"user","text":"hi"},{"kind":"assistant","text":"ok"}]"#
    );
}

#[test]
fn only_user_images_are_displayed() {
    let items = history(concat!(
        r#"[{"role":"assistant","blocks":["#,
        r#"{"type":"image","data":"iVBORw0KGgo=","mime_type":"image/png"},"#,
        r#"{"type":"text","text":"done"}]}]"#,
    ));
    assert_eq!(
        serde_json::to_string(&items).expect("items encode"),
        r#"[{"kind":"assistant","text":"done"}]"#
    );
}
