//! Bounded head/tail capture of one redacted process output stream.
//!
//! Only normalized, redacted bytes reach this sink. A stream longer than the
//! limit keeps its first and last bytes; the middle is counted and dropped,
//! not stored anywhere.
use std::collections::VecDeque;

use otto_tool::result::{CappedByteCollector, RedactedSink};

pub(super) const PREVIEW_BYTES: usize = 4096;

/// One stream being collected.
pub(super) struct Output {
    limit: usize,
    prefix: CappedByteCollector,
    tail: VecDeque<u8>,
    total: usize,
}

impl Output {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            prefix: CappedByteCollector::new(limit),
            tail: VecDeque::new(),
            total: 0,
        }
    }

    fn append(&mut self, data: &[u8], atomic: bool) {
        self.total = self.total.saturating_add(data.len());
        if atomic {
            self.prefix.write_atomic(data);
        } else {
            self.prefix.write(data);
        }
        self.tail.extend(data);
        let tail_limit = self.limit / 2;
        while self.tail.len() > tail_limit {
            self.tail.pop_front();
        }
        // Discard an incomplete leading rune, including any redaction marker.
        while self.tail.front().is_some_and(|byte| byte & 0xc0 == 0x80) {
            self.tail.pop_front();
        }
    }

    pub(super) fn render(&self, name: &str) -> String {
        let prefix = std::str::from_utf8(self.prefix.bytes()).expect("redacted UTF-8");
        if self.total <= self.limit {
            return format!("{name}:\n{prefix}");
        }
        let mut head_end = self.limit.div_ceil(2).min(prefix.len());
        while !prefix.is_char_boundary(head_end) {
            head_end -= 1;
        }
        let head = &prefix[..head_end];
        let tail = String::from_utf8(self.tail.iter().copied().collect()).expect("UTF-8 tail");
        let omitted = self.total - head.len() - tail.len();
        let newline = if head.is_empty() || head.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        format!(
            "{name}:\n{head}{newline}[truncated: {omitted} bytes omitted]\n{tail}\noutput_bytes: {}",
            self.total
        )
    }
}

impl RedactedSink for Output {
    fn write(&mut self, data: &[u8]) {
        self.append(data, false);
    }
    fn write_atomic(&mut self, data: &[u8]) {
        self.append(data, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use otto_tool::result::RedactingCollector;

    #[test]
    fn short_streams_are_returned_whole() {
        let mut output = Output::new(12);
        output.write(b"all passed\n");
        assert_eq!(output.render("stdout"), "stdout:\nall passed\n");
    }

    #[test]
    fn overflow_keeps_head_and_final_failure_and_counts_the_rest() {
        let mut output = Output::new(32);
        let text = format!("begin\n{}\nFAILED: 7 tests\n", "test ok\n".repeat(100));
        for chunk in text.as_bytes().chunks(7) {
            output.write(chunk);
        }
        let result = output.render("stdout");
        assert!(result.starts_with("stdout:\nbegin\n"), "{result}");
        assert!(result.contains("FAILED: 7 tests"), "{result}");
        assert!(result.contains("bytes omitted]"), "{result}");
        assert!(result.ends_with(&format!("output_bytes: {}", text.len())));
        assert!(!result.contains("full_output"), "{result}");
        assert!(result.len() < 300);
    }

    #[test]
    fn redaction_precedes_the_preview_across_chunks() {
        let output = Output::new(10);
        let mut stream = RedactingCollector::with_collector(output, &["split-secret".into()], "•");
        for chunk in [
            b"start split-".as_slice(),
            b"secret mid\xff split-sec",
            b"ret end",
        ] {
            stream.write(chunk);
        }
        let result = stream.into_collector().render("stderr");
        assert!(!result.contains("split-secret"));
        assert!(
            !result.contains('\u{fffd}'),
            "preview split a rune: {result}"
        );
    }

    /// The head holds at most half the limit, rounded up, and never splits a
    /// rune: with a limit of 5 the head budget is 3 bytes, and the third byte
    /// is inside `é`, so the head is `ab`.
    #[test]
    fn the_head_stops_before_a_rune_that_crosses_its_budget() {
        let mut output = Output::new(5);
        output.write("ab\u{e9}xxxxxx".as_bytes());
        assert_eq!(
            output.render("stdout"),
            "stdout:\nab\n[truncated: 6 bytes omitted]\nxx\noutput_bytes: 10"
        );
    }
}
