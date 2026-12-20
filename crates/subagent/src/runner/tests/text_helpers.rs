//! The text helpers of `completion.rs` and the `otto.task_spec` definition
//! snapshot conversion of `task_spec.rs`.

use super::*;

#[test]
fn pluralize_tools_uses_the_singular_only_for_one() {
    assert_eq!(pluralize_tools(0), "0 tools");
    assert_eq!(pluralize_tools(1), "1 tool");
    assert_eq!(pluralize_tools(2), "2 tools");
}

#[test]
fn truncate_with_ellipsis_keeps_short_values_and_cuts_long_ones_to_max_chars() {
    assert_eq!(truncate_with_ellipsis("abc", 3), "abc");
    assert_eq!(truncate_with_ellipsis("abcdef", 3), "ab…");
    // Characters, not bytes: three CJK characters are nine bytes.
    assert_eq!(truncate_with_ellipsis("中文研究", 3), "中文…");
    assert_eq!(truncate_with_ellipsis("abc", 0), "");
    assert_eq!(truncate_with_ellipsis("", 0), "");
}

#[test]
fn cap_last_bytes_keeps_the_tail_and_starts_on_a_character_boundary() {
    assert_eq!(cap_last_bytes("abc", 3), "abc");
    assert_eq!(cap_last_bytes("abcdefghij", 4), "ghij");
    // "éé" is four bytes; the last three start inside the first "é", so the
    // result advances to the second one.
    assert_eq!(cap_last_bytes("éé", 3), "é");
    // "a€" is four bytes; the last two start inside the three-byte "€",
    // which leaves nothing after advancing to the end.
    assert_eq!(cap_last_bytes("a€", 2), "");
}

#[test]
fn compact_json_removes_insignificant_whitespace() {
    assert_eq!(
        compact_json("{ \"paths\" : [ \"a.txt\",\n  \"b c.txt\" ] }"),
        r#"{"paths":["a.txt","b c.txt"]}"#
    );
    assert_eq!(compact_json("[1, 2]"), "[1,2]");
}

#[test]
fn compact_json_collapses_invalid_json_onto_one_line() {
    assert_eq!(compact_json("not json\n   at all"), "not json at all");
}

#[test]
fn compact_args_preview_compacts_then_caps_in_characters() {
    assert_eq!(
        compact_args_preview("{ \"path\" : \"a.txt\" }", 60),
        r#"{"path":"a.txt"}"#
    );
    assert_eq!(
        compact_args_preview("{ \"path\" : \"a.txt\" }", 8),
        r#"{"path"…"#
    );
}

#[test]
fn to_definition_copies_every_recorded_field() {
    let snapshot = TaskSpecDefinition {
        name: "reviewer".into(),
        body: "Review the change.".into(),
        tools: Some(vec!["read".into(), "grep".into()]),
        write_policy: "owned_paths".into(),
        write_paths: vec!["docs/**".into()],
    };

    let definition = snapshot.to_definition().expect("owned_paths is recognized");

    assert_eq!(
        definition,
        Definition {
            name: "reviewer".into(),
            body: "Review the change.".into(),
            tools: Some(vec!["read".into(), "grep".into()]),
            write_policy: WritePolicy::OwnedPaths,
            write_paths: vec!["docs/**".into()],
            ..Definition::default()
        }
    );
}
