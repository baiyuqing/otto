//! The `Logger` surface: its `Debug` text, the diagnostics file that
//! `enable_diagnostics` opens, the scopes `diagnostic_scope` returns, and the
//! quoting rule for log values.
use super::*;
use otto_core::diagnostics::Kind;
use otto_redact::redactor::Redactor;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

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

fn names(home: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(home.join(".otto/logs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn rows(home: &Path) -> Vec<Value> {
    let mut rows = Vec::new();
    for name in names(home) {
        if name.ends_with(".jsonl") {
            let text = std::fs::read_to_string(home.join(".otto/logs").join(name)).unwrap();
            rows.extend(
                text.lines()
                    .map(|line| serde_json::from_str::<Value>(line).unwrap()),
            );
        }
    }
    rows
}

#[test]
fn debug_prints_the_type_name_only() {
    assert_eq!(format!("{:?}", Logger::discard()), "Logger");
}

#[test]
fn diagnostic_scope_is_none_until_diagnostics_are_enabled() {
    let logger = Logger::discard();
    assert!(
        logger
            .diagnostic_scope("session-a", "", Redactor::new(&[]))
            .is_none()
    );
}

/// `enable_diagnostics` creates `<home>/.otto/logs` (mode `0700`) with one
/// family: `diagnostic-<pid>-<id>.jsonl` (mode `0600`) starting with a
/// `process_started` record, and its `.lock` file. A second call keeps the
/// first family.
#[test]
fn enable_diagnostics_opens_one_private_family_under_the_home() {
    let home = tempfile::tempdir().unwrap();
    let logger = Logger::discard();
    logger.enable_diagnostics(home.path(), "9.8.7").unwrap();
    logger.enable_diagnostics(home.path(), "9.8.7").unwrap();

    let names = names(home.path());
    assert_eq!(names.len(), 2, "{names:?}");
    let prefix = names[0].strip_suffix(".jsonl").unwrap();
    assert_eq!(names[1], format!("{prefix}.lock"));
    assert!(
        prefix.starts_with(&format!("diagnostic-{}-", std::process::id())),
        "{prefix}"
    );
    let logs = home.path().join(".otto/logs");
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&logs), 0o700);
    assert_eq!(mode(&logs.join(&names[0])), 0o600);

    let rows = rows(home.path());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["event"], "process_started");
    assert_eq!(rows[0]["version"], "9.8.7");
    assert_eq!(rows[0]["instance"], prefix);
}

/// A scope from `diagnostic_scope` writes into the enabled file with its
/// session and task ids; dropping the logger ends the file with
/// `process_stopped`.
#[test]
fn diagnostic_scope_writes_into_the_enabled_file() {
    let home = tempfile::tempdir().unwrap();
    let logger = Logger::discard();
    logger.enable_diagnostics(home.path(), "test").unwrap();
    let scope = logger
        .diagnostic_scope("session-a", "task-a", Redactor::new(&[]))
        .expect("diagnostics are enabled");
    drop(scope.start(Kind::Turn, "turn-1", None, "chatgpt", "model"));
    logger.memory_timing("recall", "ok", Some(std::time::Duration::from_millis(1500)));
    drop(scope);
    drop(logger);

    let rows = rows(home.path());
    let events: Vec<_> = rows.iter().map(|row| row["event"].clone()).collect();
    assert_eq!(
        events,
        [
            "process_started",
            "operation_started",
            "operation_abandoned",
            "automatic_memory_operation",
            "process_stopped"
        ]
    );
    for row in &rows[1..3] {
        assert_eq!(row["session_id"], "session-a");
        assert_eq!(row["task_id"], "task-a");
        assert_eq!(row["operation_id"], "turn-1");
    }
    assert_eq!(rows[3]["stage"], "recall");
    assert_eq!(rows[3]["duration_seconds"], 1.5);
}

/// The quoting rule of `quote`: an empty value and any value with a space, a
/// quote, an equals sign, a backslash or a control character (DEL included)
/// is written as a JSON string; every other value is written as it is.
#[test]
fn quote_writes_unsafe_values_as_json_strings() {
    for value in ["", "a b", "a\"b", "a=b", "a\\b", "a\u{7f}b", "a\tb"] {
        let quoted = quote(value);
        assert!(
            quoted.len() >= 2 && quoted.starts_with('"') && quoted.ends_with('"'),
            "{value:?} -> {quoted}"
        );
        assert_eq!(serde_json::from_str::<String>(&quoted).unwrap(), value);
    }
    for value in ["plain", "a-b_c.d/e:f", "ünïcode"] {
        assert_eq!(quote(value), value);
    }

    let bytes = Arc::new(Mutex::new(Vec::new()));
    let log = Logger::new(Box::new(Sink(Arc::clone(&bytes))));
    log.info(
        "m",
        &[
            ("q", "a\"b".into()),
            ("e", "a=b".into()),
            ("b", "a\\b".into()),
        ],
    );
    let text = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
    assert!(
        text.ends_with(concat!(
            r#" level=INFO msg=m q="a\"b" e="a=b" b="a\\b""#,
            "\n"
        )),
        "{text}"
    );
}
