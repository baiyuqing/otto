use super::Args;
use crate::tool::result::decode_strict_json;

#[test]
fn empty_refs_are_absent_in_a_search() {
    let args = decode_strict_json::<Args>(
        r#"{"action":"search","query":"earlier decision","refs":[]}"#,
        &["action", "query", "refs"],
    )
    .expect("valid search arguments");
    assert_eq!(args.query.as_deref(), Some("earlier decision"));
    assert!(args.refs.is_none());
}
