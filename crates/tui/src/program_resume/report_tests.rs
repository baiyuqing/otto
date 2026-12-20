//! Whether reporting is active and the withdrawal written when the user ends
//! the program.

use super::*;
use sha2::{Digest, Sha256};

const TOKEN: &str = "dummy-token-replace-me";

fn enabled() -> ProgramResume {
    ProgramResume::new(
        Token::parse(TOKEN),
        Launch {
            program: Program::Absolute(PathBuf::from("/opt/otto/bin/otto")),
            directory: PathBuf::from("/work/project"),
            repl_flag: false,
        },
    )
}

/// The `clear=1` report for `time`: `ESC ] 7577 ; body :mac= hash ESC \`,
/// where the hash is the lowercase hexadecimal SHA-256 of `body:token`.
fn clear_report(time: &str) -> String {
    let body = format!("pid={}:time={time}:clear=1", std::process::id());
    let mac: String = Sha256::digest(format!("{body}:{TOKEN}").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("\x1b]7577;{body}:mac={mac}\x1b\\")
}

#[test]
fn a_reporter_with_a_token_is_active_until_a_write_fails() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("closed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut resume = enabled();
    assert!(resume.is_active());
    resume.observe(&mut Broken, "/s/a.jsonl");
    assert!(!resume.is_active());
}

#[test]
fn ending_the_program_withdraws_the_reported_command_once() {
    let mut resume = enabled();
    let mut reported = Vec::new();
    resume.observe(&mut reported, "/s/a.jsonl");
    assert!(!reported.is_empty());

    let mut ended = Vec::new();
    resume.end(&mut ended);
    let text = String::from_utf8(ended).expect("ASCII report");
    let time = text
        .split(':')
        .find_map(|field| field.strip_prefix("time="))
        .expect("time field");
    assert_eq!(text, clear_report(time));

    let mut again = Vec::new();
    resume.end(&mut again);
    assert!(again.is_empty(), "nothing is left to withdraw");
    resume.observe(&mut again, "/s/a.jsonl");
    assert!(!again.is_empty(), "the reporter stays active after an end");
}
