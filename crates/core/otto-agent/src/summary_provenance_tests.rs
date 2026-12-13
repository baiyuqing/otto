//! The summary input keeps each input's origin next to the input text.

use super::summary::serialize_summary_input;
use otto_core::model::{Block, InputProvenance, InputSource, InputTransport, Message, Role};

fn input(id: &str, text: &str, origin: Option<InputProvenance>) -> Message {
    Message {
        created_at: chrono::DateTime::from_timestamp(1, 0).unwrap(),
        id: id.into(),
        role: Role::User,
        blocks: vec![Block::text(text)],
        input_provenance: origin,
        ..Message::default()
    }
}

#[test]
fn compaction_serialization_keeps_origin_adjacent_to_input_not_summary_claims() {
    let messages = vec![
        input("a", "first", Some(InputProvenance::local(InputSource::Tui))),
        input(
            "b",
            "second",
            Some(InputProvenance::remote(
                InputTransport::Http,
                Some(InputSource::Connector),
            )),
        ),
    ];
    let summary = serialize_summary_input("test", &messages, "").unwrap();
    assert!(summary.find("\"source\":\"tui\"").unwrap() < summary.find("first").unwrap());
    assert!(summary.find("first").unwrap() < summary.find("\"source\":\"http\"").unwrap());
    assert!(
        summary.find("\"client_source\":\"connector\"").unwrap() < summary.find("second").unwrap()
    );
}
