//! The exact sequence-size limit, the redacted token text and the active
//! state of a supported terminal.

use super::*;

fn token() -> Token {
    Token::parse("synthetic-token-abcdefghij").expect("a valid token")
}

fn argument_report(time: u64, length: usize) -> Result<Vec<u8>, Unreportable> {
    let command = Command {
        argv: vec!["otto".to_owned(), "a".repeat(length)],
        cwd: None,
    };
    encode_report(&token(), Moment { pid: 7, time }, &command)
}

/// The limit includes the sequence of exactly [`MAX_SEQUENCE_BYTES`] bytes.
/// Base64 grows in steps of four, and the `time` digits shift the size by one
/// each, so one of four clock readings reaches the limit exactly.
#[test]
fn a_sequence_of_exactly_the_limit_is_accepted() {
    let mut exact = None;
    'search: for time in [1, 10, 100, 1000] {
        for length in 1..MAX_SEQUENCE_BYTES {
            match argument_report(time, length) {
                Ok(bytes) if bytes.len() == MAX_SEQUENCE_BYTES => {
                    exact = Some((time, length));
                    break 'search;
                }
                Ok(_) => {}
                Err(error) => {
                    assert_eq!(error, Unreportable::TooLong);
                    break;
                }
            }
        }
    }
    let (time, length) = exact.expect("a report of exactly 2048 bytes is accepted");
    let longer = argument_report(time, length + 3).expect_err("one base64 step more");
    assert_eq!(longer, Unreportable::TooLong);
}

#[test]
fn token_debug_prints_only_the_redacted_marker() {
    assert_eq!(format!("{:?}", token()), "Token(<redacted>)");
}

#[test]
fn a_supported_terminal_stays_active_until_a_write_fails() {
    let mut reporter = Reporter::new(Some(token()));
    assert!(reporter.is_active(), "nothing reported yet");
    let mut sink = Vec::new();
    reporter.report(
        &mut sink,
        Some(&Command {
            argv: vec!["otto".to_owned()],
            cwd: None,
        }),
    );
    assert!(!sink.is_empty());
    assert!(reporter.is_active(), "a command is reported");
    reporter.end(&mut sink);
    assert!(reporter.is_active(), "the record was withdrawn");
}
