use super::*;

#[test]
fn debug_output_redacts_the_encrypted_content() {
    let item = RemoteCompaction {
        provider: "chatgpt".into(),
        id: "cmp_1".into(),
        encrypted_content: "opaque-secret".into(),
    };
    assert_eq!(
        format!("{item:?}"),
        r#"RemoteCompaction { provider: "chatgpt", id: "cmp_1", encrypted_content: "[REDACTED]" }"#
    );
}
