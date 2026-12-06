use super::*;

#[test]
fn native_projection_is_readable_bounded_and_redacted_before_excerpting() {
    let private_value = ["synthetic", "private", "sample"].join("_");
    let body = format!(
        "\n  Use Unicode 測試 {private_value}\u{1b}\u{9b}\u{202e}\nDetails {}",
        "字".repeat(2000)
    );
    let record = Record {
        text: body,
        key: "opaque-key".into(),
        ..Record::default()
    };
    let text = RecallText::from_record(
        &record,
        &Redactor::new(std::slice::from_ref(&private_value)),
    )
    .expect("display text");
    assert!(text.title().starts_with("Use Unicode 測試"));
    assert!(!text.title().contains("opaque-key"));
    assert!(text.body().contains("\nDetails"));
    assert_eq!(text.body().chars().count(), 1601);
    for unsafe_text in [private_value.as_str(), "\u{1b}", "\u{9b}", "\u{202e}"] {
        assert!(!text.body().contains(unsafe_text));
    }
    let recall = LiveRecall {
        message_id: "not in debug".into(),
        outcome: RecallOutcome::Returned(vec![RecallRow {
            standing: false,
            text: Some(text),
        }]),
    };
    let debug = format!("{recall:?}");
    assert!(!debug.contains("Use Unicode"));
    assert!(!debug.contains("not in debug"));
}

#[test]
fn incomplete_redaction_withholds_content() {
    let record = Record {
        text: "Body".into(),
        ..Record::default()
    };
    assert!(RecallText::from_record(&record, &Redactor::with_completeness(&[], false)).is_none());
}
