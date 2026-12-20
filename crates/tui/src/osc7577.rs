//! Reporting of a resume command to a terminal through OSC 7577.
//!
//! The Program Resume Protocol lets a program tell its terminal which command
//! starts it again, so the terminal can run that command after the terminal
//! server restarts. A report is the sequence `ESC ] 7577 ; body ESC \`. The
//! body is `key=value` pairs joined by `:`: `pid`, `time`, either `argv`
//! (optionally followed by `cwd`) or `clear=1`, and a final `mac`. The `mac`
//! is the lowercase hexadecimal SHA-256 of the body before `:mac=`, one `:`
//! and the token the terminal put in `OSC7577_TOKEN`. It is a plain hash, not
//! an HMAC, and the token itself is never written.
//!
//! This module holds the encoding and the record of what was reported last.
//! It performs I/O only through the writer a caller passes to [`Reporter`].
//! Reports are best-effort: a failed write turns reporting off for the rest
//! of the process and is never an error for the caller.
//!
//! Specification: <https://www.superlogical.com/rex/docs/build/program-resume>.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha2::{Digest, Sha256};

/// The environment variable through which the terminal announces support and
/// hands the program its token.
pub const TOKEN_VARIABLE: &str = "OSC7577_TOKEN";
/// The largest sequence the terminal accepts, in bytes, including
/// `ESC ] 7577 ;` and the terminator.
pub const MAX_SEQUENCE_BYTES: usize = 2048;
/// The largest number of `argv` elements the terminal accepts.
pub const MAX_ARGV_ELEMENTS: usize = 64;

const PREFIX: &str = "\x1b]7577;";
const TERMINATOR: &str = "\x1b\\";
const TOKEN_MIN_BYTES: usize = 22;
const TOKEN_MAX_BYTES: usize = 64;

/// The secret that authenticates reports. It is not shown by `Debug` and has
/// no `Display`; the only use is the hash in [`Token::mac`].
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Token(<redacted>)")
    }
}

impl Token {
    /// Accepts 22 to 64 characters of `[A-Za-z0-9_-]`. Any other value means
    /// the terminal does not support the protocol.
    pub fn parse(value: &str) -> Option<Self> {
        let valid = (TOKEN_MIN_BYTES..=TOKEN_MAX_BYTES).contains(&value.len())
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
        valid.then(|| Self(value.to_owned()))
    }

    fn mac(&self, body: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(body.as_bytes());
        hash.update(b":");
        hash.update(self.0.as_bytes());
        hex::encode(hash.finalize())
    }
}

/// A command the terminal can run again: the program, its arguments and,
/// optionally, the directory to start it in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// The program first, then its arguments.
    pub argv: Vec<String>,
    /// An absolute directory, or `None` to leave the choice to the terminal.
    pub cwd: Option<PathBuf>,
}

/// Why a command cannot be written into a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreportable {
    /// `argv` has no program.
    EmptyArgv,
    /// `argv` has more than [`MAX_ARGV_ELEMENTS`] elements.
    TooManyElements,
    /// An element is the empty string.
    EmptyElement,
    /// A value contains a control character (U+0000 to U+001F, U+007F to
    /// U+009F).
    ControlCharacter,
    /// The program starts with `-`.
    ProgramStartsWithDash,
    /// The program is neither a bare command name nor an absolute path.
    RelativeProgram,
    /// The working directory is not an absolute path.
    RelativeWorkingDirectory,
    /// The working directory is not valid UTF-8.
    NonUtf8WorkingDirectory,
    /// The sequence would exceed [`MAX_SEQUENCE_BYTES`].
    TooLong,
}

/// The identity and clock reading a report carries. The terminal ignores a
/// report whose `time` is more than about 60 seconds from its clock or earlier
/// than the last accepted report of the same `pid`, so every report takes a
/// fresh moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub pid: u32,
    /// Seconds since the Unix epoch.
    pub time: u64,
}

impl Moment {
    /// This process and the current time.
    pub fn now() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        Self {
            pid: std::process::id(),
            time,
        }
    }
}

/// Encodes a report that registers `command`.
pub fn encode_report(
    token: &Token,
    moment: Moment,
    command: &Command,
) -> Result<Vec<u8>, Unreportable> {
    let mut fields = format!("argv={}", encode_argv(&command.argv)?);
    if let Some(cwd) = &command.cwd {
        fields.push_str(&format!(":cwd={}", encode_cwd(cwd)?));
    }
    finish(token, moment, &fields)
}

/// Encodes a report that withdraws the registered command.
pub fn encode_clear(token: &Token, moment: Moment) -> Vec<u8> {
    // A fixed body is always within the size limit.
    finish(token, moment, "clear=1").unwrap_or_default()
}

fn finish(token: &Token, moment: Moment, fields: &str) -> Result<Vec<u8>, Unreportable> {
    let body = format!("pid={}:time={}:{fields}", moment.pid, moment.time);
    let sequence = format!("{PREFIX}{body}:mac={}{TERMINATOR}", token.mac(&body));
    if sequence.len() > MAX_SEQUENCE_BYTES {
        return Err(Unreportable::TooLong);
    }
    Ok(sequence.into_bytes())
}

fn encode_argv(argv: &[String]) -> Result<String, Unreportable> {
    let Some((program, _)) = argv.split_first() else {
        return Err(Unreportable::EmptyArgv);
    };
    if argv.len() > MAX_ARGV_ELEMENTS {
        return Err(Unreportable::TooManyElements);
    }
    if argv.iter().any(String::is_empty) {
        return Err(Unreportable::EmptyElement);
    }
    if argv.iter().any(|element| has_control(element)) {
        return Err(Unreportable::ControlCharacter);
    }
    if program.starts_with('-') {
        return Err(Unreportable::ProgramStartsWithDash);
    }
    if program.contains('/') && !program.starts_with('/') {
        return Err(Unreportable::RelativeProgram);
    }
    Ok(argv
        .iter()
        .map(|element| BASE64.encode(element.as_bytes()))
        .collect::<Vec<_>>()
        .join(","))
}

fn encode_cwd(cwd: &Path) -> Result<String, Unreportable> {
    let text = cwd.to_str().ok_or(Unreportable::NonUtf8WorkingDirectory)?;
    if has_control(text) {
        return Err(Unreportable::ControlCharacter);
    }
    if !text.starts_with('/') {
        return Err(Unreportable::RelativeWorkingDirectory);
    }
    Ok(BASE64.encode(text.as_bytes()))
}

fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

/// What the terminal holds for this process, as far as this process knows.
#[derive(Debug)]
enum State {
    /// The terminal did not announce support; nothing is ever written.
    Unsupported,
    /// A write failed; nothing is written from then on.
    WriteFailed,
    /// Supported, and the terminal holds no command from this process.
    Nothing(Token),
    /// Supported, and the terminal holds this command from this process.
    Reported(Token, Command),
}

/// How a report treats a command equal to the one already reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delivery {
    /// Nothing is written for an unchanged command.
    WhenChanged,
    /// The command is written again with a new `time`, for example after the
    /// process regained the terminal.
    Always,
}

/// Records what was reported and writes the reports that change it.
#[derive(Debug)]
pub struct Reporter {
    state: State,
}

impl Reporter {
    /// `token` is `None` when the terminal did not announce support.
    pub fn new(token: Option<Token>) -> Self {
        Self {
            state: match token {
                Some(token) => State::Nothing(token),
                None => State::Unsupported,
            },
        }
    }

    /// Whether a report can still be written.
    pub fn is_active(&self) -> bool {
        matches!(self.state, State::Nothing(_) | State::Reported(..))
    }

    /// Brings the terminal's record in line with `wanted`, the command that
    /// resumes this process now (`None` when there is none). Writes nothing
    /// when the record already matches.
    pub fn report(&mut self, writer: &mut dyn Write, wanted: Option<&Command>) {
        self.deliver(writer, wanted, Delivery::WhenChanged);
    }

    /// Like [`Reporter::report`], but writes `wanted` again even when the
    /// record matches. Call it when the process regains the terminal.
    pub fn report_again(&mut self, writer: &mut dyn Write, wanted: Option<&Command>) {
        self.deliver(writer, wanted, Delivery::Always);
    }

    /// Withdraws the record because the user ended the program. Call it only
    /// for a user's decision to end the program, never for a signal or the
    /// loss of the terminal: the record is needed in exactly those cases.
    pub fn end(&mut self, writer: &mut dyn Write) {
        self.deliver(writer, None, Delivery::WhenChanged);
    }

    fn deliver(&mut self, writer: &mut dyn Write, wanted: Option<&Command>, delivery: Delivery) {
        let Some(bytes) = self.transition(Moment::now(), wanted, delivery) else {
            return;
        };
        if writer
            .write_all(&bytes)
            .and_then(|()| writer.flush())
            .is_err()
        {
            self.state = State::WriteFailed;
        }
    }

    /// Computes the next state and the bytes to write, assuming the write
    /// succeeds.
    fn transition(
        &mut self,
        moment: Moment,
        wanted: Option<&Command>,
        delivery: Delivery,
    ) -> Option<Vec<u8>> {
        let state = std::mem::replace(&mut self.state, State::Unsupported);
        let (next, bytes) = match (state, wanted) {
            (State::Unsupported, _) => (State::Unsupported, None),
            (State::WriteFailed, _) => (State::WriteFailed, None),
            (State::Nothing(token), None) => (State::Nothing(token), None),
            (State::Nothing(token), Some(command)) => {
                match encode_report(&token, moment, command) {
                    Ok(bytes) => (State::Reported(token, command.clone()), Some(bytes)),
                    // Nothing was registered, so there is nothing to withdraw.
                    Err(_) => (State::Nothing(token), None),
                }
            }
            (State::Reported(token, _), None) => {
                let bytes = encode_clear(&token, moment);
                (State::Nothing(token), Some(bytes))
            }
            (State::Reported(token, old), Some(command)) => {
                if old == *command && delivery == Delivery::WhenChanged {
                    (State::Reported(token, old), None)
                } else {
                    match encode_report(&token, moment, command) {
                        Ok(bytes) => (State::Reported(token, command.clone()), Some(bytes)),
                        // The new command cannot be reported; withdraw the old
                        // one so the terminal does not resume it.
                        Err(_) => {
                            let bytes = encode_clear(&token, moment);
                            (State::Nothing(token), Some(bytes))
                        }
                    }
                }
            }
        };
        self.state = next;
        bytes
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod limit_tests;
