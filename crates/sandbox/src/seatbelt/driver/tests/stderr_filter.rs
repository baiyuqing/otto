//! [`StderrFilter`] and [`BoundedCollector`] against in-memory writers.
//!
//! The contract comes from the driver module documentation: a first line
//! starting `sandbox-exec:` is withheld and latches the driver, a first line
//! starting `sandbox-exec: execvp()` is withheld without latching, and other
//! output is buffered only while its first line could still be a diagnostic.

use std::io::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::Error;
use crate::seatbelt::driver::stderr_filter::{BoundedCollector, StderrFilter};

/// A writer whose every write fails.
struct FailingWriter;

impl std::io::Write for FailingWriter {
    fn write(&mut self, _data: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("refused"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_bounded_collector_keeps_exactly_its_limit() {
    let mut collector = BoundedCollector::new(4);
    assert_eq!(collector.write(b"abcd").expect("write"), 4);
    assert!(!collector.overflowed(), "4 bytes fit a limit of 4");
    assert_eq!(collector.write(b"e").expect("write"), 1);
    assert!(collector.overflowed(), "the fifth byte overflows");
    assert_eq!(collector.into_bytes(), b"abcd");
}

#[test]
fn a_bounded_collector_overflows_on_one_large_write() {
    let mut collector = BoundedCollector::new(4);
    assert_eq!(collector.write(b"abcdef").expect("write"), 6);
    assert!(collector.overflowed());
    assert_eq!(collector.into_bytes(), b"abcd");
}

#[test]
fn a_diagnostic_line_is_withheld_and_latches_when_the_line_ends() {
    let latched = AtomicUsize::new(0);
    let latch = || {
        latched.fetch_add(1, Ordering::SeqCst);
    };
    let mut destination = Vec::new();
    {
        let mut filter = StderrFilter::new(&mut destination, Some(&latch));
        let line = b"sandbox-exec: profile error\n";
        assert_eq!(filter.write(line).expect("write"), line.len());
        assert!(
            filter.infrastructure_failure(),
            "a complete diagnostic line is classified before finish"
        );
        assert_eq!(latched.load(Ordering::SeqCst), 1);
        assert_eq!(filter.write(b"later output\n").expect("write"), 13);
        assert_eq!(filter.finish(), Ok(()));
        assert!(filter.infrastructure_failure());
    }
    assert_eq!(latched.load(Ordering::SeqCst), 1);
    assert!(destination.is_empty(), "{destination:?}");
}

#[test]
fn a_diagnostic_split_across_writes_is_withheld() {
    let latched = AtomicUsize::new(0);
    let latch = || {
        latched.fetch_add(1, Ordering::SeqCst);
    };
    let mut destination = Vec::new();
    {
        let mut filter = StderrFilter::new(&mut destination, Some(&latch));
        filter.write_all(b"sand").expect("first part");
        filter
            .write_all(b"box-exec: denied\n")
            .expect("second part");
        assert!(filter.infrastructure_failure());
        assert_eq!(filter.finish(), Ok(()));
    }
    assert_eq!(latched.load(Ordering::SeqCst), 1);
    assert!(destination.is_empty(), "{destination:?}");
}

#[test]
fn a_diagnostic_without_a_newline_is_classified_at_finish() {
    let latched = AtomicUsize::new(0);
    let latch = || {
        latched.fetch_add(1, Ordering::SeqCst);
    };
    let mut destination = Vec::new();
    {
        let mut filter = StderrFilter::new(&mut destination, Some(&latch));
        filter
            .write_all(b"sandbox-exec: no newline")
            .expect("write");
        assert!(!filter.infrastructure_failure(), "the line is not complete");
        assert_eq!(filter.finish(), Ok(()));
        assert!(filter.infrastructure_failure());
    }
    assert_eq!(latched.load(Ordering::SeqCst), 1);
    assert!(destination.is_empty(), "{destination:?}");
}

#[test]
fn a_diagnostic_longer_than_the_decision_limit_is_withheld() {
    let mut destination = Vec::new();
    {
        let mut filter = StderrFilter::new(&mut destination, None);
        let mut line = b"sandbox-exec:".to_vec();
        line.extend(std::iter::repeat_n(
            b'a',
            3 * super::super::STDERR_DECISION_LIMIT,
        ));
        assert_eq!(filter.write(&line).expect("write"), line.len());
        assert!(filter.infrastructure_failure());
        filter.write_all(b"tail\n").expect("write");
        assert_eq!(filter.finish(), Ok(()));
    }
    assert!(destination.is_empty(), "{} bytes leaked", destination.len());
}

#[test]
fn an_execvp_diagnostic_is_withheld_without_latching() {
    let latched = AtomicUsize::new(0);
    let latch = || {
        latched.fetch_add(1, Ordering::SeqCst);
    };
    let mut destination = Vec::new();
    {
        let mut filter = StderrFilter::new(&mut destination, Some(&latch));
        filter
            .write_all(b"sandbox-exec: execvp() of 'missing' failed: No such file or directory\n")
            .expect("write");
        assert_eq!(filter.finish(), Ok(()));
        assert!(!filter.infrastructure_failure());
    }
    assert_eq!(latched.load(Ordering::SeqCst), 0);
    assert!(destination.is_empty(), "{destination:?}");
}

#[test]
fn ordinary_output_passes_through_before_its_line_ends() {
    let mut destination = Vec::new();
    {
        let mut filter = StderrFilter::new(&mut destination, None);
        filter.write_all(b"hello").expect("write");
        drop(filter);
    }
    assert_eq!(
        destination, b"hello",
        "text that cannot begin a diagnostic is not buffered"
    );
    let mut destination = Vec::new();
    {
        let mut filter = StderrFilter::new(&mut destination, None);
        filter.write_all(b"hello").expect("write");
        filter.write_all(b" world\n").expect("write");
        assert_eq!(filter.finish(), Ok(()));
        assert!(!filter.infrastructure_failure());
    }
    assert_eq!(destination, b"hello world\n");
}

#[test]
fn a_first_line_that_is_empty_makes_the_output_ordinary() {
    let mut destination = Vec::new();
    let output = b"\nsandbox-exec: second line\n";
    {
        let mut filter = StderrFilter::new(&mut destination, None);
        assert_eq!(filter.write(output).expect("write"), output.len());
        assert_eq!(filter.finish(), Ok(()));
        assert!(!filter.infrastructure_failure());
    }
    assert_eq!(destination, output);
}

#[test]
fn a_diagnostic_prefix_still_pending_at_finish_is_flushed() {
    let mut destination = Vec::new();
    {
        let mut filter = StderrFilter::new(&mut destination, None);
        filter.write_all(b"sand").expect("write");
        assert_eq!(filter.finish(), Ok(()));
        assert!(!filter.infrastructure_failure());
    }
    assert_eq!(destination, b"sand");
}

#[test]
fn a_failed_destination_write_makes_finish_fail() {
    let mut destination = FailingWriter;
    let mut filter = StderrFilter::new(&mut destination, None);
    assert!(filter.write(b"ordinary\n").is_err());
    assert_eq!(filter.finish(), Err(Error::ChildWait));
}
