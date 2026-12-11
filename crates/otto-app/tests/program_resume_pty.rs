//! OSC 7577 program resume reports of the built binary, observed on a PTY.
//!
//! The TUI is started with `OSC7577_TOKEN` set (the terminal's announcement of
//! support) against the scripted loopback provider. The tests decode the raw
//! output, check that each report equals what the encoder produces for the
//! decoded values (which verifies the `mac` with the test token), and check
//! that no program the binary starts inherits the token.

use std::fs::File;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use base64::Engine as _;
use otto_platform::program_resume::{
    Command as Resume, Moment, Token, encode_clear, encode_report,
};
use otto_runtime::fixtures::scripted_provider::{Script, serve, text_reply, tool_call_reply};

mod binary_harness;
use binary_harness::pty::{Shared, raw_contains, wait_for_screen_text, wait_until};

const TOKEN: &str = "pty-token-0123456789abcdef";
const PROMPT: &str = "send the scripted prompt";
const REPLY: &str = "reply visible over the resume test";
const INTRODUCER: &[u8] = b"\x1b]7577;";

struct Fixture {
    home: tempfile::TempDir,
    workspace: tempfile::TempDir,
}

impl Fixture {
    fn new(replies: Vec<String>) -> Self {
        let home = tempfile::tempdir().expect("home");
        let workspace = tempfile::Builder::new()
            .prefix("otto-resume-workspace-")
            .tempdir()
            .expect("workspace");
        let (base_url, _requests) = serve(Script {
            replies,
            served: Default::default(),
        });
        std::fs::create_dir_all(home.path().join("Library/Caches")).expect("cache base");
        let config_dir = home.path().join(".config/otto");
        std::fs::create_dir_all(&config_dir).expect("config dir");
        std::fs::write(
            config_dir.join("config.toml"),
            binary_harness::model_config(&base_url, "OTTO_API_KEY"),
        )
        .expect("write config");
        Self { home, workspace }
    }

    fn command(&self, token: Option<&str>, ui: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_otto"));
        command
            .env_clear()
            .env("HOME", self.home.path())
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("SHELL", "/bin/sh")
            .env("OTTO_API_KEY", "sk-e2e-not-a-real-key")
            .arg("--cwd")
            .arg(self.workspace.path())
            .arg("--ui")
            .arg(ui);
        if let Some(token) = token {
            command.env("OSC7577_TOKEN", token);
        }
        if let Some(tmpdir) = std::env::var_os("TMPDIR") {
            command.env("TMPDIR", tmpdir);
        }
        command
    }
}

/// One decoded report and the exact bytes it was read from.
#[derive(Debug)]
struct Report {
    raw: Vec<u8>,
    pid: u32,
    time: u64,
    argv: Option<Vec<String>>,
    cwd: Option<String>,
}

impl Report {
    fn is_clear(&self) -> bool {
        self.argv.is_none()
    }

    /// The report is what the encoder writes for these values and the test
    /// token, which also verifies the `mac`.
    fn assert_authentic(&self) {
        let moment = Moment {
            pid: self.pid,
            time: self.time,
        };
        let token = Token::parse(TOKEN).expect("test token");
        let expected = match &self.argv {
            None => encode_clear(&token, moment),
            Some(argv) => encode_report(
                &token,
                moment,
                &Resume {
                    argv: argv.clone(),
                    cwd: self.cwd.as_ref().map(PathBuf::from),
                },
            )
            .expect("reportable"),
        };
        assert_eq!(
            String::from_utf8_lossy(&self.raw),
            String::from_utf8_lossy(&expected)
        );
    }
}

fn decode(value: &str) -> String {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value)
        .expect("base64");
    String::from_utf8(bytes).expect("UTF-8")
}

fn reports(shared: &Shared) -> Vec<Report> {
    let raw = shared.raw.lock().unwrap();
    let mut found = Vec::new();
    let mut rest: &[u8] = &raw;
    while let Some(start) = rest
        .windows(INTRODUCER.len())
        .position(|window| window == INTRODUCER)
    {
        let tail = &rest[start..];
        let Some(end) = tail.windows(2).position(|window| window == b"\x1b\\") else {
            break;
        };
        let sequence = &tail[..end + 2];
        let body = std::str::from_utf8(&sequence[INTRODUCER.len()..end]).expect("ASCII");
        let field = |name: &str| {
            body.split(':')
                .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
        };
        found.push(Report {
            raw: sequence.to_vec(),
            pid: field("pid").expect("pid").parse().expect("decimal pid"),
            time: field("time").expect("time").parse().expect("decimal time"),
            argv: field("argv").map(|argv| argv.split(',').map(decode).collect()),
            cwd: field("cwd").map(decode),
        });
        rest = &tail[end + 2..];
    }
    found
}

/// Types the prompt and waits until the turn is over and the reply is shown.
fn run_one_turn(master: &mut File, shared: &Shared) {
    wait_for_screen_text(shared, "❯");
    master
        .write_all(format!("{PROMPT}\r").as_bytes())
        .expect("type the prompt");
    wait_for_screen_text(shared, REPLY);
    // The runtime reports the input as delivered once the turn is over.
    wait_for_screen_text(shared, "delivered; /inputs for recovery status");
}

fn exit_tui(master: &mut File, child: &mut Child) {
    master.write_all(b"/exit\r").expect("type /exit");
    let status = child.wait().expect("wait for otto");
    assert!(status.success(), "otto exited with {status:?}");
}

/// `on_path` is true when the harness `PATH` resolves `otto` to the binary
/// under test, which makes the reported program the bare name.
fn assert_resume_command(
    report: &Report,
    fixture: &Fixture,
    child_pid: Option<u32>,
    on_path: bool,
) {
    report.assert_authentic();
    if let Some(pid) = child_pid {
        assert_eq!(report.pid, pid);
    }
    let argv = report.argv.as_ref().expect("an argv report");
    assert_eq!(argv.len(), 3, "{argv:?}");
    if on_path {
        assert_eq!(argv[0], "otto");
    } else {
        assert_eq!(
            std::fs::canonicalize(&argv[0]).expect("program exists"),
            std::fs::canonicalize(env!("CARGO_BIN_EXE_otto")).expect("binary exists")
        );
    }
    assert_eq!(argv[1], "--resume");
    let session = Path::new(&argv[2]);
    assert!(session.is_file(), "session file {session:?} does not exist");
    assert!(session.starts_with(fixture.home.path()), "{session:?}");
    assert_eq!(
        std::fs::canonicalize(report.cwd.as_ref().expect("cwd")).expect("cwd exists"),
        std::fs::canonicalize(fixture.workspace.path()).expect("workspace exists")
    );
}

#[test]
fn the_tui_reports_the_resume_command_once_and_clears_it_when_the_user_exits() {
    let fixture = Fixture::new(vec![text_reply(REPLY)]);
    let (mut master, mut child, shared) =
        binary_harness::pty::spawn(fixture.command(Some(TOKEN), "tui"));
    wait_for_screen_text(&shared, "❯");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !raw_contains(&shared, INTRODUCER),
        "no session file exists before the first turn, so nothing is reported"
    );

    run_one_turn(&mut master, &shared);
    wait_until(&shared, "the resume report", |shared| {
        !reports(shared).is_empty()
    });
    // Status ticks run every 500 ms; an unchanged command is not written again.
    std::thread::sleep(Duration::from_millis(1500));
    let seen = reports(&shared);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_resume_command(&seen[0], &fixture, Some(child.id()), false);

    exit_tui(&mut master, &mut child);
    wait_until(&shared, "the clear report", |shared| {
        reports(shared).len() == 2
    });
    let seen = reports(&shared);
    assert!(seen[1].is_clear(), "{seen:?}");
    seen[1].assert_authentic();
    assert_eq!(seen[1].pid, child.id());
    assert!(!raw_contains(&shared, TOKEN.as_bytes()), "token written");
}

#[test]
fn the_tui_reports_again_after_it_is_continued_from_a_suspend() {
    let fixture = Fixture::new(vec![text_reply(REPLY)]);
    let (mut master, mut child, shared) =
        binary_harness::job_control::spawn(fixture.command(Some(TOKEN), "tui"));
    run_one_turn(&mut master, &shared);
    wait_until(&shared, "the resume report", |shared| {
        !reports(shared).is_empty()
    });
    binary_harness::job_control::cycle(&mut master, &child, &shared, "❯");
    wait_until(&shared, "the report after the continue", |shared| {
        reports(shared).len() == 2
    });
    let seen = reports(&shared);
    assert_resume_command(&seen[0], &fixture, None, false);
    assert_resume_command(&seen[1], &fixture, None, false);
    assert_eq!(seen[0].pid, seen[1].pid);
    assert_eq!(seen[0].argv, seen[1].argv);
    assert!(seen[1].time >= seen[0].time);
    exit_tui(&mut master, &mut child);
}

#[test]
fn nothing_is_written_without_a_valid_token() {
    for token in [None, Some("short"), Some("not valid characters!!!!!!")] {
        let fixture = Fixture::new(vec![text_reply(REPLY)]);
        let (mut master, mut child, shared) =
            binary_harness::pty::spawn(fixture.command(token, "tui"));
        run_one_turn(&mut master, &shared);
        std::thread::sleep(Duration::from_millis(700));
        exit_tui(&mut master, &mut child);
        binary_harness::pty::wait_for_raw_bytes(&shared, b"\x1b[?1049l");
        assert!(
            !raw_contains(&shared, INTRODUCER),
            "token {token:?} must not enable reporting"
        );
    }
}

#[test]
fn a_program_the_tui_starts_does_not_inherit_the_token() {
    let fixture = Fixture::new(vec![]);
    let bin = fixture.home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin directory");
    let rex = bin.join("rex");
    // The TUI starts `rex` when REX_BLOCK is set; the mock records whether the
    // token is in its environment and answers with no title.
    std::fs::write(
        &rex,
        "#!/bin/sh\nif [ -n \"${OSC7577_TOKEN+set}\" ]; then r=present; else r=absent; fi\n\
         printf '%s' \"$r\" > \"$HOME/rex-environment\"\nexit 1\n",
    )
    .expect("write mock rex");
    std::fs::set_permissions(&rex, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    let mut command = fixture.command(Some(TOKEN), "tui");
    command
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", bin.display()),
        )
        .env("REX_SESSION", "session:test")
        .env("REX_BLOCK", "block:test");
    let (mut master, mut child, shared) = binary_harness::pty::spawn(command);
    wait_for_screen_text(&shared, "❯");
    let record = fixture.home.path().join("rex-environment");
    wait_until(&shared, "the mock rex to run", |_| record.is_file());
    assert_eq!(std::fs::read_to_string(&record).expect("record"), "absent");
    exit_tui(&mut master, &mut child);
}

#[test]
fn a_process_tool_call_does_not_see_the_token() {
    let fixture = Fixture::new(vec![
        tool_call_reply(
            "call-1",
            "run_process",
            r#"{"program":"make","args":["check"]}"#,
        ),
        text_reply("all done"),
    ]);
    std::fs::write(
        fixture.workspace.path().join("Makefile"),
        "check:\n\t@printenv OSC7577_TOKEN > token-seen.txt || test $$? -eq 1\n",
    )
    .expect("write process fixture");
    let output = fixture
        .command(Some(TOKEN), "repl")
        .args(["--sandbox", "off", "--prompt", "run the tool call"])
        .output()
        .expect("run otto");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let seen = std::fs::read_to_string(fixture.workspace.path().join("token-seen.txt"))
        .expect("the process ran");
    assert_eq!(seen, "", "the process tool inherited the token");
    assert!(!String::from_utf8_lossy(&output.stdout).contains(TOKEN));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(TOKEN));
}

#[test]
fn the_repl_repeats_a_ui_repl_flag_and_clears_on_exit() {
    let fixture = Fixture::new(vec![text_reply(REPLY)]);
    let (mut master, mut child, shared) =
        binary_harness::pty::spawn(fixture.command(Some(TOKEN), "repl"));
    wait_for_screen_text(&shared, "Session:");
    master
        .write_all(format!("{PROMPT}\r").as_bytes())
        .expect("type the prompt");
    wait_for_screen_text(&shared, REPLY);
    wait_until(&shared, "the resume report", |shared| {
        !reports(shared).is_empty()
    });
    let seen = reports(&shared);
    let argv = seen[0].argv.clone().expect("argv");
    assert_eq!(argv.len(), 5, "{argv:?}");
    assert_eq!(argv[3..], ["--ui", "repl"]);
    seen[0].assert_authentic();
    assert_eq!(seen[0].pid, child.id());

    master.write_all(b"/exit\r").expect("type /exit");
    let status = child.wait().expect("wait");
    assert!(status.success(), "{status:?}");
    wait_until(&shared, "the clear report", |shared| {
        reports(shared).last().is_some_and(Report::is_clear)
    });
}

#[test]
fn the_program_is_the_bare_name_when_path_resolves_otto_to_the_running_binary() {
    let fixture = Fixture::new(vec![text_reply(REPLY)]);
    let bin = fixture.home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin directory");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_otto"), bin.join("otto")).expect("symlink");
    let mut command = fixture.command(Some(TOKEN), "tui");
    command.env(
        "PATH",
        format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", bin.display()),
    );
    let (mut master, mut child, shared) = binary_harness::pty::spawn(command);
    run_one_turn(&mut master, &shared);
    wait_until(&shared, "the resume report", |shared| {
        !reports(shared).is_empty()
    });
    let seen = reports(&shared);
    assert_resume_command(&seen[0], &fixture, Some(child.id()), true);
    exit_tui(&mut master, &mut child);
}
