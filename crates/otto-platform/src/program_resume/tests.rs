use super::*;

const TOKEN: &str = "dummy-token-replace-me";
const MOMENT: Moment = Moment {
    pid: 74877,
    time: 1795543200,
};

fn token() -> Token {
    Token::parse(TOKEN).expect("vector token is valid")
}

fn command(argv: &[&str], cwd: Option<&str>) -> Command {
    Command {
        argv: argv.iter().map(|element| (*element).to_owned()).collect(),
        cwd: cwd.map(PathBuf::from),
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("a report is ASCII")
}

#[test]
fn conformance_vector_clear() {
    assert_eq!(
        text(encode_clear(&token(), MOMENT)),
        "\x1b]7577;pid=74877:time=1795543200:clear=1:mac=\
         c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93\x1b\\"
    );
}

#[test]
fn conformance_vector_argv() {
    let report = encode_report(
        &token(),
        MOMENT,
        &command(
            &[
                "nvim",
                "-S",
                "/home/user/.local/state/nvim/sessions/8f2c1d.vim",
            ],
            None,
        ),
    )
    .expect("reportable");
    assert_eq!(
        text(report),
        "\x1b]7577;pid=74877:time=1795543200:argv=bnZpbQ==,LVM=,\
         L2hvbWUvdXNlci8ubG9jYWwvc3RhdGUvbnZpbS9zZXNzaW9ucy84ZjJjMWQudmlt\
         :mac=9dbb99bfb856749a87563839d7ce9062818d78cf25909db93f309e0cd3b1909b\x1b\\"
    );
}

#[test]
fn conformance_vector_argv_with_cwd() {
    let report = encode_report(
        &token(),
        MOMENT,
        &command(&["lazygit"], Some("/home/user/src/project")),
    )
    .expect("reportable");
    assert_eq!(
        text(report),
        "\x1b]7577;pid=74877:time=1795543200:argv=bGF6eWdpdA==:\
         cwd=L2hvbWUvdXNlci9zcmMvcHJvamVjdA==\
         :mac=35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1\x1b\\"
    );
}

#[test]
fn token_accepts_only_22_to_64_url_safe_characters() {
    assert!(Token::parse(&"a".repeat(21)).is_none());
    assert!(Token::parse(&"a".repeat(22)).is_some());
    assert!(Token::parse(&"a".repeat(64)).is_some());
    assert!(Token::parse(&"a".repeat(65)).is_none());
    assert!(Token::parse("AZaz09_-AZaz09_-AZaz09").is_some());
    assert!(Token::parse("aaaaaaaaaaaaaaaaaaaaaa=").is_none());
    assert!(Token::parse("aaaaaaaaaaaaaaaaaaaaaa b").is_none());
    assert!(Token::parse("aaaaaaaaaaaaaaaaaaaaaaé").is_none());
    assert!(Token::parse("").is_none());
}

#[test]
fn token_debug_does_not_show_the_secret() {
    let shown = format!("{:?}", token());
    assert!(!shown.contains("dummy"), "{shown}");
}

#[test]
fn reports_never_contain_the_token() {
    let report = text(encode_clear(&token(), MOMENT));
    assert!(!report.contains(TOKEN));
}

fn reason(argv: &[&str], cwd: Option<&str>) -> Unreportable {
    encode_report(&token(), MOMENT, &command(argv, cwd)).expect_err("must be rejected")
}

#[test]
fn rejects_each_unreportable_command() {
    assert_eq!(reason(&[], None), Unreportable::EmptyArgv);
    assert_eq!(reason(&["otto", ""], None), Unreportable::EmptyElement);
    assert_eq!(
        reason(&["otto", "a\nb"], None),
        Unreportable::ControlCharacter
    );
    assert_eq!(
        reason(&["otto", "a\u{7f}"], None),
        Unreportable::ControlCharacter
    );
    assert_eq!(
        reason(&["otto", "a\u{85}"], None),
        Unreportable::ControlCharacter
    );
    assert_eq!(
        reason(&["/bin/otto\u{1b}"], None),
        Unreportable::ControlCharacter
    );
    assert_eq!(
        reason(&["-otto"], None),
        Unreportable::ProgramStartsWithDash
    );
    assert_eq!(reason(&["./otto"], None), Unreportable::RelativeProgram);
    assert_eq!(reason(&["bin/otto"], None), Unreportable::RelativeProgram);
    assert_eq!(
        reason(&["otto"], Some("relative/dir")),
        Unreportable::RelativeWorkingDirectory
    );
    assert_eq!(
        reason(&["otto"], Some("/tmp/a\tb")),
        Unreportable::ControlCharacter
    );
}

#[test]
fn non_utf8_working_directory_is_rejected() {
    use std::os::unix::ffi::OsStrExt;
    let cwd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xff"));
    let command = Command {
        argv: vec!["otto".to_owned()],
        cwd: Some(cwd),
    };
    assert_eq!(
        encode_report(&token(), MOMENT, &command),
        Err(Unreportable::NonUtf8WorkingDirectory)
    );
}

#[test]
fn a_dash_after_the_program_and_a_bare_name_or_absolute_path_are_accepted() {
    for program in ["otto", "/usr/local/bin/otto"] {
        assert!(encode_report(&token(), MOMENT, &command(&[program, "-x"], None)).is_ok());
    }
}

#[test]
fn argv_is_limited_to_64_elements() {
    let mut argv = vec!["otto"; MAX_ARGV_ELEMENTS];
    assert!(encode_report(&token(), MOMENT, &command(&argv, None)).is_ok());
    argv.push("x");
    assert_eq!(reason(&argv, None), Unreportable::TooManyElements);
}

#[test]
fn the_sequence_is_limited_to_2048_bytes() {
    // Find the longest single argument that still fits, then one byte more.
    let fits = |length: usize| {
        let long = "a".repeat(length);
        encode_report(&token(), MOMENT, &command(&["otto", &long], None))
    };
    let mut longest = 0;
    for length in 1..2048 {
        match fits(length) {
            Ok(bytes) => {
                assert!(bytes.len() <= MAX_SEQUENCE_BYTES);
                longest = length;
            }
            Err(error) => {
                assert_eq!(error, Unreportable::TooLong);
                break;
            }
        }
    }
    assert!(longest > 1000, "longest argument was {longest}");
    // Base64 grows in steps of 4 characters per 3 input bytes, so the longest
    // accepted report is within 4 bytes of the limit.
    let size = fits(longest).expect("fits").len();
    assert!(size > MAX_SEQUENCE_BYTES - 4, "size {size}");
}

fn at(time: u64) -> Moment {
    Moment { pid: 7, time }
}

fn reporter() -> Reporter {
    Reporter::new(Some(token()))
}

#[test]
fn an_unsupported_terminal_is_never_written_to() {
    let mut reporter = Reporter::new(None);
    let wanted = command(&["otto"], None);
    assert!(
        reporter
            .transition(at(1), Some(&wanted), Delivery::Always)
            .is_none()
    );
    let mut sink = Vec::new();
    reporter.report(&mut sink, Some(&wanted));
    reporter.end(&mut sink);
    assert!(sink.is_empty());
    assert!(!reporter.is_active());
}

#[test]
fn an_unchanged_command_is_written_once() {
    let mut reporter = reporter();
    let wanted = command(&["otto", "--resume", "/s/a.jsonl"], None);
    let first = reporter.transition(at(1), Some(&wanted), Delivery::WhenChanged);
    assert!(first.is_some());
    let second = reporter.transition(at(2), Some(&wanted), Delivery::WhenChanged);
    assert!(second.is_none());
}

#[test]
fn a_forced_report_writes_again_with_the_new_time() {
    let mut reporter = reporter();
    let wanted = command(&["otto", "--resume", "/s/a.jsonl"], None);
    let first = reporter
        .transition(at(1), Some(&wanted), Delivery::WhenChanged)
        .expect("first report");
    let again = reporter
        .transition(at(2), Some(&wanted), Delivery::Always)
        .expect("forced report");
    assert_ne!(first, again);
    assert!(text(again).contains("time=2:"));
}

#[test]
fn a_changed_command_replaces_the_reported_one() {
    let mut reporter = reporter();
    let first = command(&["otto", "--resume", "/s/a.jsonl"], None);
    let second = command(&["otto", "--resume", "/s/b.jsonl"], None);
    reporter.transition(at(1), Some(&first), Delivery::WhenChanged);
    let bytes = reporter
        .transition(at(2), Some(&second), Delivery::WhenChanged)
        .expect("replacement");
    assert!(!text(bytes).contains("clear=1"));
}

#[test]
fn losing_the_command_writes_clear_once() {
    let mut reporter = reporter();
    let wanted = command(&["otto", "--resume", "/s/a.jsonl"], None);
    reporter.transition(at(1), Some(&wanted), Delivery::WhenChanged);
    let bytes = reporter
        .transition(at(2), None, Delivery::WhenChanged)
        .expect("clear");
    assert!(text(bytes).contains("clear=1"));
    assert!(
        reporter
            .transition(at(3), None, Delivery::WhenChanged)
            .is_none()
    );
}

#[test]
fn nothing_is_written_when_nothing_was_reported_and_nothing_is_wanted() {
    let mut reporter = reporter();
    assert!(
        reporter
            .transition(at(1), None, Delivery::WhenChanged)
            .is_none()
    );
}

#[test]
fn a_command_that_cannot_be_reported_clears_the_previous_one() {
    let mut reporter = reporter();
    let good = command(&["otto", "--resume", "/s/a.jsonl"], None);
    let bad = command(&["otto", "--resume", "/s/a\nb.jsonl"], None);
    reporter.transition(at(1), Some(&good), Delivery::WhenChanged);
    let bytes = reporter
        .transition(at(2), Some(&bad), Delivery::WhenChanged)
        .expect("clear");
    assert!(text(bytes).contains("clear=1"));
    // The record is gone, so an unreportable command now writes nothing.
    assert!(
        reporter
            .transition(at(3), Some(&bad), Delivery::WhenChanged)
            .is_none()
    );
}

#[test]
fn an_unreportable_first_command_writes_nothing() {
    let mut reporter = reporter();
    let bad = command(&["./otto"], None);
    assert!(
        reporter
            .transition(at(1), Some(&bad), Delivery::WhenChanged)
            .is_none()
    );
}

#[test]
fn end_clears_only_a_reported_command() {
    let mut sink = Vec::new();
    let mut reporter = reporter();
    reporter.end(&mut sink);
    assert!(sink.is_empty());
    reporter.report(&mut sink, Some(&command(&["otto"], None)));
    let reported = sink.len();
    assert!(reported > 0);
    reporter.end(&mut sink);
    assert!(text(sink[reported..].to_vec()).contains("clear=1"));
}

struct FailingWriter;

impl Write for FailingWriter {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("closed"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failed_write_disables_later_writes() {
    let mut reporter = reporter();
    let wanted = command(&["otto"], None);
    reporter.report(&mut FailingWriter, Some(&wanted));
    assert!(!reporter.is_active());
    let mut sink = Vec::new();
    reporter.report_again(&mut sink, Some(&wanted));
    reporter.end(&mut sink);
    assert!(sink.is_empty());
}
