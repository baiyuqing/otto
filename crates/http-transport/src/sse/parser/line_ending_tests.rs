//! Line terminators. The WHATWG Server-Sent Events rules accept `\r\n`, `\n`
//! and a lone `\r` as the end of a line. A `\r` that is followed by any byte
//! other than `\n` ends the line by itself, and that byte is the first byte of
//! the next line.

use super::*;

fn data_event(data: &str) -> SseEvent {
    SseEvent {
        event: None,
        data: data.to_string(),
    }
}

#[test]
fn lone_cr_before_a_field_keeps_the_first_byte_of_the_next_line() {
    // Lines: "data: one", "data: two", "".
    let mut parser = SseParser::new(10_000);
    assert_eq!(
        parser.feed(b"data: one\rdata: two\n\n"),
        Ok(vec![data_event("one\ntwo")])
    );
}

#[test]
fn lone_cr_followed_by_cr_ends_the_line_and_then_ends_a_blank_line() {
    // Lines: "data: a", "" (dispatches "a"), "data: b", "" (dispatches "b").
    let mut parser = SseParser::new(10_000);
    assert_eq!(
        parser.feed(b"data: a\r\rdata: b\n\n"),
        Ok(vec![data_event("a"), data_event("b")])
    );
}

#[test]
fn lone_cr_before_an_event_field_keeps_the_event_name() {
    // Lines: "data: x", "event: update", "".
    let mut parser = SseParser::new(10_000);
    assert_eq!(
        parser.feed(b"data: x\revent: update\n\n"),
        Ok(vec![SseEvent {
            event: Some("update".to_string()),
            data: "x".to_string(),
        }])
    );
}
