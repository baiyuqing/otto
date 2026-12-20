//! The process log: `time=<RFC 3339> level=<LEVEL> msg=<event> key=value ...` lines.

use std::sync::{Arc, Mutex, OnceLock};
mod diagnostics;

/// ponytail: no logging crate is pinned and the server writes a handful of
/// fixed lines, so a small formatter beats adding `tracing` plus a subscriber.
/// Swap for `tracing` if any other crate needs structured logs.
pub struct Logger {
    diagnostics: OnceLock<Arc<diagnostics::Log>>,
    sink: Mutex<Box<dyn std::io::Write + Send>>,
}

impl std::fmt::Debug for Logger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Logger")
    }
}

impl Logger {
    pub fn stderr() -> Self {
        Self::new(Box::new(std::io::stderr()))
    }

    /// Suppresses ordinary stderr lines for terminal frontends. Startup can
    /// still enable the separate content-free diagnostic file sink.
    pub fn discard() -> Self {
        Self::new(Box::new(std::io::sink()))
    }

    pub fn new(sink: Box<dyn std::io::Write + Send>) -> Self {
        Self {
            diagnostics: OnceLock::new(),
            sink: Mutex::new(sink),
        }
    }

    /// Enables a separate content-free file sink, including on terminal-safe
    /// discard loggers. Ordinary stderr lines are never copied into this file.
    pub fn enable_diagnostics(
        &self,
        home: &std::path::Path,
        version: &'static str,
    ) -> std::io::Result<()> {
        if self.diagnostics.get().is_none() {
            let log = diagnostics::Log::open(home, version)?;
            let _ = self.diagnostics.set(log);
        }
        Ok(())
    }

    pub fn diagnostic_scope(
        &self,
        session: &str,
        task: &str,
        redactor: otto_redact::redactor::Redactor,
    ) -> Option<Arc<dyn otto_core::diagnostics::Diagnostics>> {
        self.diagnostics
            .get()
            .map(|log| log.scope(session, task, redactor))
    }

    /// Content-free timing message, available even when ordinary TUI stderr is suppressed.
    pub fn memory_timing(
        &self,
        stage: &'static str,
        outcome: &'static str,
        duration: Option<std::time::Duration>,
    ) {
        let seconds = duration.map(|duration| duration.as_secs_f64());
        if let Some(log) = self.diagnostics.get() {
            let mut event = serde_json::json!({"schema_version": 1, "event": "automatic_memory_operation", "stage": stage, "outcome": outcome});
            if let Some(seconds) = seconds {
                event["duration_seconds"] = serde_json::json!(seconds);
            }
            log.write(event);
        } else {
            let mut fields = vec![("stage", stage.to_owned()), ("outcome", outcome.to_owned())];
            if let Some(seconds) = seconds {
                fields.push(("duration_seconds", seconds.to_string()));
            }
            self.info("automatic_memory_operation", &fields);
        }
    }

    pub fn info(&self, message: &str, fields: &[(&str, String)]) {
        self.write("INFO", message, fields);
    }

    pub fn warn(&self, message: &str, fields: &[(&str, String)]) {
        self.write("WARN", message, fields);
    }

    pub fn error(&self, message: &str, fields: &[(&str, String)]) {
        self.write("ERROR", message, fields);
    }

    fn write(&self, level: &str, message: &str, fields: &[(&str, String)]) {
        let mut line = format!(
            "time={} level={level} msg={}",
            chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
            quote(message)
        );
        for (key, value) in fields {
            line.push(' ');
            line.push_str(key);
            line.push('=');
            line.push_str(&quote(value));
        }
        line.push('\n');
        let mut sink = self
            .sink
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let _ = sink.write_all(line.as_bytes());
        let _ = sink.flush();
    }
}

/// The log quoting rule: quote an empty value, and any value carrying a space,
/// a quote, an equals sign, a backslash, or a control character.
fn quote(value: &str) -> String {
    let unsafe_byte = value.is_empty()
        || value
            .chars()
            .any(|c| c <= ' ' || c == '"' || c == '=' || c == '\\' || c == '\u{7f}');
    if unsafe_byte {
        serde_json::to_string(value).unwrap_or_else(|_| format!("{value:?}"))
    } else {
        value.to_string()
    }
}

/// Reduces a client-supplied `X-Request-ID` or ACP `_meta.otto.requestId` to at most 64 printable ASCII
/// bytes, per the design's trust-and-safety rule.
pub fn request_id(raw: &[u8]) -> String {
    raw.iter()
        .take(64)
        .filter(|byte| (0x20..0x7f).contains(*byte))
        .map(|&byte| byte as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn levels_and_quoting_keep_the_line_format() {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let log = Logger::new(Box::new(Sink(Arc::clone(&bytes))));
        log.warn("slow", &[("detail", "a b".to_string())]);
        log.info("ok", &[]);
        let text = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert!(
            lines[0].contains(" level=WARN msg=slow detail=\"a b\""),
            "{text}"
        );
        assert!(lines[1].contains(" level=INFO msg=ok"), "{text}");
    }

    /// Selects what the re-executed test binary logs through, `discard` or
    /// `stderr`.
    const STDERR_CHILD: &str = "OTTO_LOG_STDERR_TEST_CHILD";

    /// Runs `stderr_child_logs` in a child test process logging through
    /// `logger` and returns its stderr.
    fn child_stderr(logger: &str) -> String {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::stderr_child_logs", "--nocapture"])
            .env(STDERR_CHILD, logger)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed; 0 failed;"),
            "{stdout}"
        );
        String::from_utf8(output.stderr).unwrap()
    }

    /// The child side of the two tests below; without the variable it logs
    /// nothing.
    #[test]
    fn stderr_child_logs() {
        let log = match std::env::var(STDERR_CHILD).as_deref() {
            Ok("discard") => Logger::discard(),
            Ok("stderr") => Logger::stderr(),
            _ => return,
        };
        log.error("x", &[("k", "v".to_string())]);
        log.warn("y", &[]);
        log.info("z", &[]);
        log.memory_timing("stage", "ok", None);
    }

    /// Terminal frontends use the discard logger so that log lines never
    /// reach the screen: no byte at any level reaches the process's stderr.
    #[test]
    fn discard_writes_nothing_and_does_not_fail() {
        assert_eq!(child_stderr("discard"), "");
    }

    /// The control for the test above: the same calls through the stderr
    /// logger are visible in the child's stderr.
    #[test]
    fn stderr_logger_writes_every_level_to_the_process_stderr() {
        let stderr = child_stderr("stderr");
        for line in [
            "level=ERROR msg=x k=v",
            "level=WARN msg=y",
            "level=INFO msg=z",
        ] {
            assert!(stderr.contains(line), "{stderr}");
        }
        assert!(
            stderr.contains("msg=automatic_memory_operation stage=stage outcome=ok"),
            "{stderr}"
        );
    }

    #[test]
    fn request_id_keeps_printable_ascii_up_to_64_bytes() {
        assert_eq!(request_id(b"ab\x01\x7fc d"), "abc d");
        assert_eq!(request_id(&[b'a'; 100]).len(), 64);
        assert_eq!(request_id(b"\x01\x02"), "");
    }
}

#[cfg(test)]
mod logger_tests;
