//! The `max_event_bytes` limit of `SseParser`, tested at the limit and one byte
//! over it. Two counts are compared with the limit: the bytes of an event's
//! data, including the `\n` that joins two `data:` lines (the bytes of
//! `SseEvent::data`), and the bytes buffered for a line that has no line
//! terminator yet. Either count may equal the limit. One byte more returns the
//! error `sse event exceeds <limit> bytes`.

use super::*;

fn data_event(data: &str) -> SseEvent {
    SseEvent {
        event: None,
        data: data.to_string(),
    }
}

fn exceeds(limit: usize) -> Result<Vec<SseEvent>, String> {
    Err(format!("sse event exceeds {limit} bytes"))
}

#[test]
fn feed_accepts_event_data_of_exactly_the_limit() {
    // One line: "hello" is 5 bytes.
    let mut parser = SseParser::new(5);
    assert_eq!(
        parser.feed(b"data: hello\n\n"),
        Ok(vec![data_event("hello")])
    );

    // Two lines: "hello" (5) + "\n" (1) + "world" (5) = 11 bytes.
    let mut parser = SseParser::new(11);
    let events = parser.feed(b"data: hello\ndata: world\n\n").unwrap();
    assert_eq!(events, vec![data_event("hello\nworld")]);
    assert_eq!(events[0].data.len(), 11);
}

#[test]
fn feed_rejects_event_data_one_byte_over_the_limit() {
    // One line: "hello" is 5 bytes.
    let mut parser = SseParser::new(4);
    assert_eq!(parser.feed(b"data: hello\n\n"), exceeds(4));

    // Two lines: "hello\nworld" is 11 bytes.
    let mut parser = SseParser::new(10);
    assert_eq!(parser.feed(b"data: hello\ndata: world\n\n"), exceeds(10));
}

#[test]
fn feed_buffers_an_unterminated_line_of_exactly_the_limit() {
    // "data: abcd" is 10 bytes and has no line terminator yet.
    let mut parser = SseParser::new(10);
    assert_eq!(parser.feed(b"data: abcd"), Ok(vec![]));
    assert_eq!(parser.feed(b"\n\n"), Ok(vec![data_event("abcd")]));
}

#[test]
fn feed_counts_an_unterminated_line_across_chunks() {
    let mut parser = SseParser::new(10);
    // 8 bytes, then 10 bytes buffered: at the limit, no error.
    assert_eq!(parser.feed(b"data: ab"), Ok(vec![]));
    assert_eq!(parser.feed(b"cd"), Ok(vec![]));
    // 11 bytes buffered, still without a line terminator.
    assert_eq!(parser.feed(b"e"), exceeds(10));
}

#[test]
fn finish_accepts_a_trailing_line_that_brings_the_data_to_exactly_the_limit() {
    // "abcde" (5) + "\n" (1) + "abcd" (4) = 10 bytes. The 9 bytes "data:abcd"
    // stay buffered without a terminator until `finish`.
    let mut parser = SseParser::new(10);
    assert_eq!(parser.feed(b"data: abcde\ndata:abcd"), Ok(vec![]));
    assert_eq!(parser.finish(), Ok(Some(data_event("abcde\nabcd"))));
}

#[test]
fn finish_rejects_a_trailing_line_that_brings_the_data_one_byte_over_the_limit() {
    // "abcde" (5) + "\n" (1) + "abcde" (5) = 11 bytes. The buffered
    // "data:abcde" is 10 bytes, so `feed` accepts it.
    let mut parser = SseParser::new(10);
    assert_eq!(parser.feed(b"data: abcde\ndata:abcde"), Ok(vec![]));
    assert_eq!(
        parser.finish(),
        Err("sse event exceeds 10 bytes".to_string())
    );
}
