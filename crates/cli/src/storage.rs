//! Read-only usage inspection: `otto storage window-peaks`.

use std::io::Write;
use std::path::Path;

use otto_storage::Connection;

pub fn run(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let result = match args {
        [command, database, session] if command == "window-peaks" => {
            window_peaks(Path::new(database), session, stdout)
        }
        _ => {
            let _ = writeln!(
                stderr,
                "usage: otto storage window-peaks <usage.db> <session-id>"
            );
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(()) => {
            let _ = writeln!(stderr, "storage operation failed");
            1
        }
    }
}

fn window_peaks(path: &Path, session: &str, stdout: &mut dyn Write) -> Result<(), ()> {
    let connection = Connection::open_read_only(path).map_err(|_| ())?;
    let mut statement = connection
        .prepare(
            "SELECT task_id, MAX(input_tokens), COUNT(*) FROM usage_events \
         WHERE session_id=? AND usage_present=1 GROUP BY task_id ORDER BY (task_id<>''),task_id",
        )
        .map_err(|_| ())?;
    let rows = statement
        .query_map([session], |row| {
            Ok((
                row.get::<String>(0)?,
                row.get::<i64>(1)?,
                row.get::<i64>(2)?,
            ))
        })
        .map_err(|_| ())?;
    let mut peaks = Vec::new();
    for row in rows {
        let (task, peak, requests) = row.map_err(|_| ())?;
        peaks.push(serde_json::json!({"window": if task.is_empty() { "main" } else { &task }, "peakInput": peak, "requests": requests}));
    }
    serde_json::to_writer(&mut *stdout, &peaks).map_err(|_| ())?;
    writeln!(stdout).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run_command(command: &str, path: &Path) -> (i32, Vec<u8>, Vec<u8>) {
        let args = [
            command.to_owned(),
            path.to_str().unwrap().to_owned(),
            "session-a".to_owned(),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = run(&args, &mut stdout, &mut stderr);
        (status, stdout, stderr)
    }

    #[test]
    fn window_peaks_reports_only_measured_requests_in_the_selected_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.db");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE usage_events (
                     session_id TEXT NOT NULL, task_id TEXT NOT NULL,
                     input_tokens INTEGER NOT NULL, usage_present INTEGER NOT NULL
                 );
                 INSERT INTO usage_events VALUES
                     ('session-a', 'task-b', 25, 1),
                     ('session-a', '', 10, 1),
                     ('session-a', 'task-a', 8, 1),
                     ('session-a', '', 14, 1),
                     ('session-a', 'task-a', 4, 1),
                     ('session-a', '', 900, 0),
                     ('session-b', '', 800, 1);",
            )
            .unwrap();
        drop(connection);

        let (status, stdout, stderr) = run_command("window-peaks", &path);
        assert_eq!(status, 0);
        assert!(stderr.is_empty());
        assert!(stdout.ends_with(b"\n"));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&stdout).unwrap(),
            json!([
                {"window": "main", "peakInput": 14, "requests": 2},
                {"window": "task-a", "peakInput": 8, "requests": 2},
                {"window": "task-b", "peakInput": 25, "requests": 1},
            ])
        );
    }

    #[test]
    fn unknown_storage_subcommand_is_a_usage_error() {
        let (status, stdout, stderr) = run_command("unknown", Path::new("unused.db"));
        assert_eq!(status, 2);
        assert!(stdout.is_empty());
        assert_eq!(
            stderr,
            b"usage: otto storage window-peaks <usage.db> <session-id>\n"
        );
    }

    #[test]
    fn window_peaks_fails_without_creating_a_missing_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.db");
        let (status, stdout, stderr) = run_command("window-peaks", &path);
        assert_eq!(status, 1);
        assert!(stdout.is_empty());
        assert_eq!(stderr, b"storage operation failed\n");
        assert!(!path.exists());
    }
}
