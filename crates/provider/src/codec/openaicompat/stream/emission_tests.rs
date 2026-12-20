//! `StreamAssembler::emitted` before and without any emitted event.
use super::*;

#[test]
fn chunks_without_content_do_not_mark_the_stream_emitted() {
    let mut assembler = StreamAssembler::new();
    assert!(!assembler.emitted());
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":null,\"reasoning\":\"\",\"tool_calls\":[]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":0}}\n\n",
    );
    let mut events = Vec::new();
    assembler
        .push(body.as_bytes(), &mut |event| events.push(event))
        .unwrap();
    assert!(events.is_empty());
    assert!(!assembler.emitted());
    assembler
        .push(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n",
            &mut |event| events.push(event),
        )
        .unwrap();
    assert!(assembler.emitted());
    assert_eq!(events, vec![StreamEvent::TextDelta { text: "a".into() }]);
}
