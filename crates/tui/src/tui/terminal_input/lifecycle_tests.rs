//! The mode record read by the panic hook, the real-stdout wrappers, the
//! terminal event mapping and multi-notch wheel coalescing.
use super::*;
use crossterm::event::{KeyCode, KeyModifiers};
use std::io::Write as _;
use std::sync::atomic::AtomicBool;

/// `?1000`, `?1002` and `?1006` mouse reporting, bracketed paste, then the
/// Kitty keyboard flag that disambiguates Ctrl+Enter.
const ENABLE: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[?2004h\x1b[>1u";
/// The reverse order: keyboard flags, paste, then the three mouse modes.
const RESTORE: &[u8] = b"\x1b[<1u\x1b[?2004l\x1b[?1006l\x1b[?1002l\x1b[?1000l";
const CHILD: &str = "OTTO_TUI_TERMINAL_MODES_TEST_CHILD";

/// Accepts the `write` calls for which `accept(call index)` is true.
struct Writes {
    calls: usize,
    accept: fn(usize) -> bool,
    bytes: Vec<u8>,
}

impl io::Write for Writes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let call = self.calls;
        self.calls += 1;
        if !(self.accept)(call) {
            return Err(io::Error::other("synthetic write failure"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failed_paste_request_still_records_the_enabled_mouse_mode() {
    let record = AtomicBool::new(false);
    let mut writer = Writes {
        calls: 0,
        accept: |call| call == 0,
        bytes: Vec::new(),
    };
    let mut input = TerminalInput::new();
    assert!(input.enable_recorded(&mut writer, &record).is_err());
    assert!(input.mouse_active);
    assert!(!input.paste_active);
    assert_eq!(writer.bytes, b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    assert!(record.load(Ordering::SeqCst), "mouse reporting is still on");
    // Clear the modes so that `Drop` writes nothing to the real stdout.
    input.restore(io::sink()).unwrap();
}

#[test]
fn a_failed_paste_restore_still_records_the_enabled_paste_mode() {
    let record = AtomicBool::new(true);
    let mut writer = Writes {
        calls: 0,
        accept: |call| call > 0,
        bytes: Vec::new(),
    };
    let mut input = TerminalInput {
        mouse_active: true,
        paste_active: true,
    };
    assert!(input.restore_recorded(&mut writer, &record).is_err());
    assert!(!input.mouse_active);
    assert!(input.paste_active);
    assert_eq!(writer.bytes, b"\x1b[?1006l\x1b[?1002l\x1b[?1000l");
    assert!(record.load(Ordering::SeqCst), "bracketed paste is still on");
    // The panic hook can then still reset the terminal.
    let mut reset = Vec::new();
    reset_input_modes(&record, &mut reset);
    assert_eq!(reset, TERMINAL_INPUT_MODES_RESET);
    input.restore(io::sink()).unwrap();
}

#[test]
fn resize_redraws_and_only_key_presses_are_forwarded() {
    assert!(matches!(
        map_terminal_event(TermEvent::Resize(80, 24)),
        Some(TuiEvent::Redraw)
    ));
    let press = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
    assert!(matches!(
        map_terminal_event(TermEvent::Key(press)),
        Some(TuiEvent::Key(key)) if key == press
    ));
    for kind in [KeyEventKind::Release, KeyEventKind::Repeat] {
        let key = KeyEvent::new_with_kind(KeyCode::Char('a'), KeyModifiers::NONE, kind);
        assert!(
            map_terminal_event(TermEvent::Key(key)).is_none(),
            "{kind:?}"
        );
    }
}

/// A batch adds a ready wheel event only while the sum stays within 64
/// notches; the first event that does not fit is kept for the next batch.
#[test]
fn wheel_batches_add_multi_notch_events_only_up_to_64_steps() {
    let wheel = |steps| TuiEvent::Wheel { up: true, steps };
    let mut events = [wheel(10), wheel(50), wheel(4)].into_iter();
    let (batch, pending) = coalesce_terminal_event(wheel(10), || events.next());
    assert!(matches!(
        batch,
        TuiEvent::Wheel {
            up: true,
            steps: 20
        }
    ));
    assert!(matches!(
        pending,
        Some(TuiEvent::Wheel {
            up: true,
            steps: 50
        })
    ));

    let (batch, pending) = coalesce_terminal_event(pending.unwrap(), || events.next());
    assert!(matches!(
        batch,
        TuiEvent::Wheel {
            up: true,
            steps: 54
        }
    ));
    assert!(pending.is_none());

    let mut events = [wheel(4), wheel(1)].into_iter();
    let (batch, pending) = coalesce_terminal_event(wheel(60), || events.next());
    assert!(matches!(
        batch,
        TuiEvent::Wheel {
            up: true,
            steps: 64
        }
    ));
    assert!(pending.is_none());
    assert!(matches!(
        events.next(),
        Some(TuiEvent::Wheel { steps: 1, .. })
    ));
}

fn name_of<F: Fn()>(_: &F) -> String {
    let path = std::any::type_name::<F>();
    let path = path.strip_suffix("::{{closure}}").unwrap_or(path);
    path.split_once("::")
        .map_or(path, |(_, test)| test)
        .to_owned()
}

fn mark(name: &str) {
    let mut stdout = io::stdout();
    stdout
        .write_all(format!("<mark:{name}>").as_bytes())
        .unwrap();
    stdout.flush().unwrap();
}

/// Runs in the re-executed test binary, whose stdout is a pipe the parent
/// test reads, so no escape sequence reaches the terminal running the tests.
fn write_modes_to_stdout() {
    mark("start");
    let mut input = TerminalInput::new();
    input.enable_terminal().unwrap();
    mark("enabled");
    input.restore_terminal().unwrap();
    mark("restored");
    reset_terminal_input_modes_after_panic();
    mark("panic-after-restore");
    input.enable_terminal().unwrap();
    mark("enabled-again");
    reset_terminal_input_modes_after_panic();
    mark("panic");
    reset_terminal_input_modes_after_panic();
    mark("second-panic");
    drop(input);
    mark("dropped");
}

/// The bytes written between consecutive `<mark:...>` markers.
fn segments(stdout: &[u8], names: &[&str]) -> Vec<Vec<u8>> {
    let positions: Vec<(usize, usize)> = names
        .iter()
        .map(|name| {
            let marker = format!("<mark:{name}>").into_bytes();
            let start = stdout
                .windows(marker.len())
                .position(|window| window == marker)
                .unwrap_or_else(|| panic!("marker {name} missing"));
            (start, start + marker.len())
        })
        .collect();
    positions
        .windows(2)
        .map(|pair| stdout[pair[0].1..pair[1].0].to_vec())
        .collect()
}

#[test]
fn real_stdout_wrappers_drop_and_panic_reset_write_the_mode_sequences() {
    if std::env::var_os(CHILD).is_some() {
        write_modes_to_stdout();
        return;
    }
    let name = name_of(&|| {});
    let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", &name, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the terminal-mode scenario process");
    let stdout = child.stdout;
    assert!(
        child.status.success(),
        "terminal-mode scenario failed: {}{}",
        String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    let names = [
        "start",
        "enabled",
        "restored",
        "panic-after-restore",
        "enabled-again",
        "panic",
        "second-panic",
        "dropped",
    ];
    let expected: Vec<&[u8]> = vec![
        ENABLE,
        RESTORE,
        b"",
        ENABLE,
        TERMINAL_INPUT_MODES_RESET,
        b"",
        RESTORE,
    ];
    let actual = segments(&stdout, &names);
    for ((name, actual), expected) in names[1..].iter().zip(&actual).zip(&expected) {
        assert_eq!(
            String::from_utf8_lossy(actual),
            String::from_utf8_lossy(expected),
            "bytes before <mark:{name}>"
        );
    }
}
