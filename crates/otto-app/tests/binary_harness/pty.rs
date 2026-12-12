//! The PTY screen scraper shared by `tui_pty.rs` and `tui_attach_pty.rs`.
//! See the module doc of `tui_pty.rs` for why it is this small.

use std::sync::Mutex;
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthChar;

pub const WAIT_TIMEOUT: Duration = Duration::from_secs(10);
/// The `/context` panel header up to the model name, for the fixture model
/// `gpt-test`. Do not wait on the bare word "Context": the footer always
/// renders a `Context ` label, so it never leaves the screen.
pub const CONTEXT_PANEL_HEADER: &str = "Context  gpt-test";
const WIDE_CONTINUATION: char = '\0';

/// A minimal terminal screen, built only for the ANSI vocabulary ratatui's
/// crossterm backend and Otto's OSC title and status reports can emit (see the
/// module doc). Fragmentation-tolerant: `feed` buffers an incomplete escape
/// sequence or a multi-byte UTF-8 character split across two reads.
pub struct Screen {
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    cells: Vec<Vec<char>>,
    cursor_visible: bool,
    pending: Vec<u8>,
}

impl Screen {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            x: 0,
            y: 0,
            cells: vec![vec![' '; width]; height],
            cursor_visible: true,
            pending: Vec::new(),
        }
    }

    /// Consumes newly-read bytes. Fails closed: any control sequence outside
    /// the vocabulary in the module doc is an `Err`, not a silent skip.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.pending.extend_from_slice(bytes);
        loop {
            let Some(&first) = self.pending.first() else {
                return Ok(());
            };
            if first == 0x1b {
                if self.pending.len() < 2 {
                    return Ok(()); // wait for the rest of the escape sequence
                }
                if self.pending[1] == b']' {
                    let prefix = [b"\x1b]7501;".as_slice(), b"\x1b]7577;", b"\x1b]2;"]
                        .into_iter()
                        .find(|prefix| {
                            let compared = self.pending.len().min(prefix.len());
                            self.pending[..compared] == prefix[..compared]
                        })
                        .ok_or_else(|| "unsupported OSC sequence".to_string())?;
                    if self.pending.len() < prefix.len() {
                        return Ok(()); // wait for the complete OSC selector
                    }
                    let mut end = prefix.len();
                    loop {
                        let Some(&byte) = self.pending.get(end) else {
                            return Ok(()); // wait for BEL or ST
                        };
                        match byte {
                            0x07 => {
                                self.pending.drain(..=end);
                                break;
                            }
                            0x1b => match self.pending.get(end + 1) {
                                Some(b'\\') => {
                                    self.pending.drain(..=end + 1);
                                    break;
                                }
                                Some(_) => {
                                    return Err("unsupported control byte in OSC".to_string());
                                }
                                None => return Ok(()), // fragmented ST
                            },
                            0x00..=0x1f | 0x7f => {
                                return Err("unsupported control byte in OSC".to_string());
                            }
                            _ => end += 1,
                        }
                    }
                    continue;
                }
                if self.pending[1] != b'[' {
                    return Err(format!("unsupported escape 0x{:02x}", self.pending[1]));
                }
                let mut end = 2;
                while end < self.pending.len()
                    && (matches!(self.pending[end], b'0'..=b'9' | b';' | b'?')
                        || (end == 2 && matches!(self.pending[end], b'>' | b'<')))
                {
                    end += 1;
                }
                let Some(&final_byte) = self.pending.get(end) else {
                    return Ok(()); // wait for the final byte
                };
                let params = self.pending[2..end].to_vec();
                self.apply_csi(&params, final_byte)?;
                self.pending.drain(..=end);
                continue;
            }
            if first == b'\r' || first == b'\n' {
                if first == b'\r' {
                    self.x = 0;
                } else {
                    self.y = self.y.saturating_add(1).min(self.height.saturating_sub(1));
                }
                self.pending.remove(0);
                continue;
            }
            if first < 0x20 || first == 0x7f {
                return Err(format!("unsupported control byte 0x{first:02x}"));
            }
            let mut end = 0;
            while end < self.pending.len()
                && self.pending[end] != 0x1b
                && self.pending[end] >= 0x20
                && self.pending[end] != 0x7f
            {
                end += 1;
            }
            match std::str::from_utf8(&self.pending[..end]) {
                Ok(text) => {
                    let text = text.to_string();
                    self.write_text(&text);
                    self.pending.drain(..end);
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    if valid > 0 {
                        let text = std::str::from_utf8(&self.pending[..valid])
                            .expect("checked")
                            .to_string();
                        self.write_text(&text);
                        self.pending.drain(..valid);
                    } else if error.error_len().is_none() {
                        return Ok(()); // incomplete multi-byte char; wait for more
                    } else {
                        return Err("invalid utf-8 in pty output".to_string());
                    }
                }
            }
        }
    }

    fn apply_csi(&mut self, params: &[u8], final_byte: u8) -> Result<(), String> {
        let params_str =
            std::str::from_utf8(params).map_err(|_| "non-ascii CSI params".to_string())?;
        // Kitty keyboard flags push (`CSI > <digits> u`) and pop
        // (`CSI < <digits> u`) are content-inert input modes; raw output
        // assertions verify that the TUI pushes and pops them.
        if let Some(flags) = params_str.strip_prefix(['>', '<'])
            && final_byte == b'u'
            && !flags.is_empty()
            && flags.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Ok(());
        }
        let (private, digits) = match params_str.strip_prefix('?') {
            Some(rest) => (true, rest),
            None => (false, params_str),
        };
        if digits.contains('?') {
            return Err(format!("unsupported CSI params: {params_str}"));
        }
        let numbers: Vec<i64> = if digits.is_empty() {
            Vec::new()
        } else {
            digits
                .split(';')
                .map(|part| part.parse().unwrap_or(0))
                .collect()
        };
        match (private, final_byte) {
            (false, b'H') | (false, b'f') => {
                let row = numbers.first().copied().unwrap_or(1).max(1) as usize;
                let col = numbers.get(1).copied().unwrap_or(1).max(1) as usize;
                self.y = (row - 1).min(self.height.saturating_sub(1));
                self.x = (col - 1).min(self.width.saturating_sub(1));
                Ok(())
            }
            (true, b'h') if numbers == [25] => {
                self.cursor_visible = true;
                Ok(())
            }
            (true, b'l') if numbers == [25] => {
                self.cursor_visible = false;
                Ok(())
            }
            // Input modes are content-inert; raw output assertions verify
            // that the TUI enables and restores them.
            (true, b'h') | (true, b'l')
                if matches!(
                    numbers.as_slice(),
                    [1000] | [1002] | [1003] | [1006] | [1015] | [2004]
                ) =>
            {
                Ok(())
            }
            (true, b'h') if numbers == [1049] => {
                for row in &mut self.cells {
                    row.fill(' ');
                }
                self.x = 0;
                self.y = 0;
                Ok(())
            }
            // The raw byte log, not the grid, asserts the restored main screen.
            (true, b'l') if numbers == [1049] => Ok(()),
            // SGR: content-inert (never changes which character occupies a cell).
            (false, b'm') => Ok(()),
            // Cursor query emitted when the resumed backend clears the screen.
            (false, b'n') if numbers == [6] => Ok(()),
            (false, b'J') if numbers == [2] => {
                for row in &mut self.cells {
                    row.fill(' ');
                }
                Ok(())
            }
            _ => Err(format!(
                "unsupported CSI: {}{}{}",
                if private { "?" } else { "" },
                params_str,
                final_byte as char
            )),
        }
    }

    fn write_text(&mut self, text: &str) {
        for ch in text.chars() {
            let width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if width == 0 {
                continue;
            }
            if self.x + width > self.width {
                self.x = 0;
                self.y += 1;
            }
            if self.y >= self.height {
                // ponytail: no scrollback model; overflow past the bottom
                // row is dropped instead of shifting rows up. Upgrade path:
                // implement scroll-up if a test needs content that would
                // scroll off a fixed-size screen.
                break;
            }
            for x in self.x..(self.x + width) {
                self.clear_cell(x);
            }
            self.cells[self.y][self.x] = ch;
            if width == 2 {
                self.cells[self.y][self.x + 1] = WIDE_CONTINUATION;
            }
            self.x += width;
        }
    }

    fn clear_cell(&mut self, x: usize) {
        if self.cells[self.y][x] == WIDE_CONTINUATION {
            self.cells[self.y][x - 1] = ' ';
        } else if x + 1 < self.width && self.cells[self.y][x + 1] == WIDE_CONTINUATION {
            self.cells[self.y][x + 1] = ' ';
        }
        self.cells[self.y][x] = ' ';
    }

    pub fn contains(&self, needle: &str) -> bool {
        self.cells
            .iter()
            .any(|row| visible_text(row).contains(needle))
    }

    pub fn dump(&self) -> String {
        self.cells
            .iter()
            .map(|row| visible_text(row))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn visible_text(row: &[char]) -> String {
    row.iter().filter(|&&ch| ch != WIDE_CONTINUATION).collect()
}

/// State shared between the test body and the background reader thread.
pub struct Shared {
    pub screen: Mutex<Screen>,
    pub raw: Mutex<Vec<u8>>,
    pub parse_error: Mutex<Option<String>>,
}

pub fn wait_until(shared: &Shared, what: &str, mut predicate: impl FnMut(&Shared) -> bool) {
    let start = Instant::now();
    loop {
        if let Some(message) = shared.parse_error.lock().unwrap().clone() {
            panic!("pty screen parse error while waiting for {what}: {message}");
        }
        if predicate(shared) {
            return;
        }
        if start.elapsed() > WAIT_TIMEOUT {
            // Release the lock before panicking so the reader thread does not
            // fail on a poisoned mutex after the real failure.
            let screen = shared.screen.lock().unwrap().dump();
            panic!("timed out after {WAIT_TIMEOUT:?} waiting for {what}\nscreen:\n{screen}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn wait_for_screen_text(shared: &Shared, needle: &str) {
    wait_until(shared, &format!("screen text {needle:?}"), |shared| {
        shared.screen.lock().unwrap().contains(needle)
    });
}

/// Waits for `needle` to stop appearing on screen. Returns at once if
/// `needle` was never drawn, so a caller that needs it to have appeared
/// first checks that separately (see [`wait_for_raw_bytes`]).
pub fn wait_for_screen_text_gone(shared: &Shared, needle: &str) {
    wait_until(
        shared,
        &format!("screen text {needle:?} to clear"),
        |shared| !shared.screen.lock().unwrap().contains(needle),
    );
}

pub fn raw_contains(shared: &Shared, needle: &[u8]) -> bool {
    let raw = shared.raw.lock().unwrap();
    raw.windows(needle.len()).any(|window| window == needle)
}

pub fn wait_for_raw_bytes(shared: &Shared, needle: &[u8]) {
    wait_until(
        shared,
        &format!("raw bytes {:?}", String::from_utf8_lossy(needle)),
        |shared| raw_contains(shared, needle),
    );
}

/// Spawns `command` in a new session on a 120x30 PTY and starts the reader
/// thread that feeds the screen. Returns the master (type into it), the child
/// and the screen.
#[allow(unsafe_code)]
pub fn spawn(
    mut command: std::process::Command,
) -> (std::fs::File, std::process::Child, std::sync::Arc<Shared>) {
    use std::io::Read as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;
    let winsize = nix::pty::Winsize {
        ws_row: 30,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let pty = nix::pty::openpty(Some(&winsize), None).expect("open a pty");
    // openpty(3) returns descriptors without FD_CLOEXEC. An inherited master
    // stays open in the child after the test process exits, so the session
    // never receives SIGHUP and the spawned shell and Otto keep running.
    for descriptor in [&pty.master, &pty.slave] {
        nix::fcntl::fcntl(
            descriptor,
            nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC),
        )
        .expect("set FD_CLOEXEC on the pty");
    }
    let master = std::fs::File::from(pty.master);
    let slave = std::fs::File::from(pty.slave);
    command
        .stdin(Stdio::from(slave.try_clone().expect("clone slave")))
        .stdout(Stdio::from(slave.try_clone().expect("clone slave")))
        .stderr(Stdio::from(slave));
    // Give the child this isolated controlling PTY, not the test runner's
    // terminal. Real job control requires a controlling terminal as well as
    // a session/process group; crossterm also uses it for window size.
    // SAFETY: runs in the forked child before exec; these libc calls use only
    // the already-installed stdin descriptor and scalar arguments.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().expect("spawn the otto binary");
    let shared = std::sync::Arc::new(Shared {
        screen: Mutex::new(Screen::new(120, 30)),
        raw: Mutex::new(Vec::new()),
        parse_error: Mutex::new(None),
    });
    let reader = std::sync::Arc::clone(&shared);
    let mut reader_master = master.try_clone().expect("clone master");
    std::thread::spawn(move || {
        use std::io::Write as _;
        let mut query_tail = Vec::new();
        let mut buffer = [0u8; 4096];
        // After a parse error the screen is no longer fed, but the master is
        // still drained: an unread PTY blocks the child's writes and `wait`.
        let mut parse_failed = false;
        loop {
            match reader_master.read(&mut buffer) {
                Ok(0) | Err(_) => return,
                Ok(read) => {
                    query_tail.extend_from_slice(&buffer[..read]);
                    let queries = query_tail
                        .windows(4)
                        .filter(|window| *window == b"\x1b[6n")
                        .count();
                    for _ in 0..queries {
                        let _ = reader_master.write_all(b"\x1b[1;1R");
                    }
                    let keep = query_tail.len().saturating_sub(3);
                    query_tail.drain(..keep);
                    reader
                        .raw
                        .lock()
                        .unwrap()
                        .extend_from_slice(&buffer[..read]);
                    if parse_failed {
                        continue;
                    }
                    if let Err(message) = reader.screen.lock().unwrap().feed(&buffer[..read]) {
                        *reader.parse_error.lock().unwrap() = Some(message);
                        parse_failed = true;
                    }
                }
            }
        }
    });
    (master, child, shared)
}

#[cfg(test)]
mod tests {
    use super::Screen;

    #[test]
    fn screen_consumes_fragmented_osc_7501_without_drawing_it() {
        let mut screen = Screen::new(20, 1);
        screen.feed(b"before").expect("visible prefix");
        screen
            .feed(b"\x1b]7501;state=working:app=otto\x1b")
            .expect("fragmented status");
        assert!(screen.contains("before"), "{}", screen.dump());
        assert!(!screen.contains("7501"), "{}", screen.dump());
        screen.feed(b"\\after").expect("status terminator and text");
        assert!(screen.contains("beforeafter"), "{}", screen.dump());

        screen
            .feed(b"\x1b]7501;state=idle\x07bell")
            .expect("BEL-terminated status");
        assert!(screen.contains("beforeafterbell"), "{}", screen.dump());
    }

    #[test]
    fn screen_consumes_kitty_keyboard_flag_sequences_without_drawing_them() {
        let mut screen = Screen::new(20, 1);
        screen
            .feed(b"ab\x1b[>1ucd\x1b[<1uef")
            .expect("push and pop");
        assert!(screen.contains("abcdef"), "{}", screen.dump());
        assert!(!screen.contains("1u"), "{}", screen.dump());

        screen.feed(b"\x1b[>").expect("fragmented push prefix");
        screen
            .feed(b"1ugh\x1b[<1")
            .expect("fragmented push and pop");
        screen.feed(b"uij").expect("pop terminator and text");
        assert!(screen.contains("abcdefghij"), "{}", screen.dump());
        assert!(!screen.contains("1u"), "{}", screen.dump());

        let mut screen = Screen::new(20, 1);
        assert!(matches!(
            screen.feed(b"\x1b[>1q"),
            Err(error) if error.starts_with("unsupported CSI")
        ));
        let mut screen = Screen::new(20, 1);
        assert!(matches!(
            screen.feed(b"\x1b[1>u"),
            Err(error) if error.starts_with("unsupported CSI")
        ));
    }

    #[test]
    fn screen_still_rejects_unknown_osc_sequences() {
        let mut screen = Screen::new(8, 1);
        assert_eq!(
            screen.feed(b"\x1b]9;notification\x07"),
            Err("unsupported OSC sequence".to_string())
        );
    }

    #[test]
    fn reader_keeps_draining_the_pty_after_a_parse_error() {
        let mut command = std::process::Command::new("/bin/sh");
        command.args([
            "-c",
            "printf '\\033]9;x\\007'; head -c 262144 /dev/zero | tr '\\0' x",
        ]);
        let (master, mut child, shared) = super::spawn(command);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll the child") {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                drop(master);
                panic!("the child blocked on an undrained PTY after a parse error");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(status.success());
        assert_eq!(
            shared.parse_error.lock().unwrap().as_deref(),
            Some("unsupported OSC sequence")
        );
        drop(master);
    }

    #[test]
    fn screen_positions_and_clears_wide_unicode_cells() {
        let mut screen = Screen::new(8, 1);
        screen.feed("中".as_bytes()).expect("wide glyph");
        screen
            .feed(b"\x1b[1;3H")
            .expect("move past both terminal columns");
        screen.feed(b"X").expect("write after wide glyph");
        assert!(screen.contains("中X"), "{}", screen.dump());

        screen
            .feed(b"\x1b[1;2H")
            .expect("move into the wide glyph's second column");
        screen.feed(b"A").expect("overwrite wide glyph");
        assert!(!screen.contains("中"), "{}", screen.dump());
        assert!(screen.contains("A"), "{}", screen.dump());
        assert!(screen.contains("X"), "{}", screen.dump());
    }
}
