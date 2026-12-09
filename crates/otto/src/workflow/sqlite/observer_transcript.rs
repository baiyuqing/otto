//! Read-only projection of one workflow attempt's session file.
//!
//! The stored `workflow_attempts.transcript_path` is never opened. The
//! directory is recomputed from the sessions root, the run, step and attempt
//! ids and the workspace key; the stored path only has to agree with it.
use super::observer::{INVALID, open, read_error};
use crate::subagent::tasks::observed::ObserverEntry;
use crate::subagent::tasks::observer::Projection;
use crate::workflow::observer::{SESSIONS_DIR, StepTranscript, TranscriptState};
use otto_platform::fsops::{Dir, open_at_no_follow, open_dir_at_no_follow, open_dir_no_follow};
use otto_storage::{OptionalExtension, params};
use std::io::Read;
use std::path::{Component, Path};

const MAX_TRANSCRIPT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_STORED_PATH_CHARS: usize = 4096;

pub(crate) fn transcript(
    db: &Path,
    workspace: &str,
    run: &str,
    step: &str,
    attempt: Option<u32>,
    sessions: Option<&dyn otto_session::SessionRepository>,
) -> Result<Option<StepTranscript>, String> {
    let Some(connection) = open(db)? else {
        return Ok(None);
    };
    connection
        .execute_batch("BEGIN DEFERRED")
        .map_err(read_error)?;
    // The join on `workflow_runs.workspace` scopes the attempt lookup: it runs
    // only for a (run, step) of the requested workspace.
    let header = connection
        .query_row(
            "SELECT substr(s.kind,1,257),s.attempt
             FROM workflow_steps s JOIN workflow_runs r ON r.id=s.run_id
             WHERE r.workspace=?1 AND r.id=?2 AND s.id=?3",
            params![workspace, run, step],
            |row| Ok((row.get::<String>(0)?, row.get::<i64>(1)?)),
        )
        .optional()
        .map_err(read_error)?;
    let stored = match header {
        Some((kind, current)) if kind != "approval" => {
            let wanted = attempt.map_or(current, i64::from);
            if wanted < 1 {
                None
            } else {
                connection
                    .query_row(
                        &format!(
                            "SELECT substr(transcript_path,1,{})
                             FROM workflow_attempts WHERE run_id=?1 AND step_id=?2 AND attempt=?3",
                            MAX_STORED_PATH_CHARS + 1
                        ),
                        params![run, step, wanted],
                        |row| row.get::<String>(0),
                    )
                    .optional()
                    .map_err(read_error)?
                    .map(|path| (wanted, path))
            }
        }
        _ => None,
    };
    connection.execute_batch("COMMIT").map_err(read_error)?;
    let Some((number, stored)) = stored else {
        return Ok(None);
    };
    let attempt = u32::try_from(number).map_err(|_| INVALID.to_owned())?;
    let projected = db
        .parent()
        .map(|parent| parent.join(SESSIONS_DIR))
        .and_then(|root| project(&root, workspace, run, step, attempt, &stored, sessions));
    let (state, entries, truncated) = match projected {
        Some((entries, truncated)) => (TranscriptState::Available, entries, truncated),
        None => (TranscriptState::Missing, Vec::new(), false),
    };
    Ok(Some(StepTranscript {
        run: run.to_owned(),
        step: step.to_owned(),
        attempt,
        state,
        entries,
        truncated,
    }))
}

/// One normal path component: not empty, not `.` or `..`, no `/`, no NUL.
fn single_component(id: &str) -> bool {
    !matches!(id, "" | "." | "..") && !id.contains(['/', '\0'])
}

/// `[A-Za-z0-9_-]{1,128}` followed by `.jsonl` or `.jsonl.ottoenc`.
fn session_file_name(name: &str) -> bool {
    otto_session::transcript_stem(name).is_some_and(|stem| {
        (1..=128).contains(&stem.len())
            && stem
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    })
}

fn descend(mut directory: Dir, relative: &Path) -> Option<Dir> {
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        directory = open_dir_at_no_follow(&directory, name.to_str()?).ok()?;
    }
    Some(directory)
}

/// The projected entries and truncation flag, or `None` for any failure.
/// An encrypted file is decrypted through `sessions`.
fn project(
    root: &Path,
    workspace: &str,
    run: &str,
    step: &str,
    attempt: u32,
    stored: &str,
    sessions: Option<&dyn otto_session::SessionRepository>,
) -> Option<(Vec<ObserverEntry>, bool)> {
    if !single_component(run) || !single_component(step) {
        return None;
    }
    let key = otto_session::workspace_key(Path::new(workspace)).ok()?;
    if !single_component(&key) {
        return None;
    }
    // Only the file name is taken from the stored path.
    let file_name = Path::new(stored).file_name()?.to_str()?;
    if !session_file_name(file_name) {
        return None;
    }
    let attempt_name = attempt.to_string();
    let directory = root.join(run).join(step).join(&attempt_name).join(&key);
    if directory.join(file_name).to_str() != Some(stored) {
        return None;
    }
    // Only the configured root resolves aliases (for example /var on macOS).
    // It is pinned from `/`; every later component is opened without
    // following links.
    let canonical = root.canonicalize().ok()?;
    let mut current = descend(
        open_dir_no_follow(Path::new("/")).ok()?,
        canonical.strip_prefix("/").ok()?,
    )?;
    for name in [run, step, attempt_name.as_str(), key.as_str()] {
        current = open_dir_at_no_follow(&current, name).ok()?;
    }
    let mut file =
        open_at_no_follow(&current, file_name, libc::O_RDONLY | libc::O_NONBLOCK).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_TRANSCRIPT_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_TRANSCRIPT_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_TRANSCRIPT_BYTES {
        return None;
    }
    // A plaintext file is parsed as read. Decryption verifies the records and
    // leaves out an incomplete last one.
    let jsonl = if file_name.ends_with(otto_session::PLAINTEXT_TRANSCRIPT_SUFFIX) {
        std::borrow::Cow::Borrowed(bytes.as_slice())
    } else {
        sessions?
            .transcript_jsonl(&directory.join(file_name), &bytes)
            .ok()?
    };
    // The writer may be appending: keep only complete lines.
    let complete = jsonl.iter().rposition(|byte| *byte == b'\n')? + 1;
    let decoded = otto_core::session::decode_pi_file(&jsonl[..complete]).ok()?;
    let leaf = decoded.entries.last().map_or("", |entry| entry.id.as_str());
    let (context, _) = otto_core::session::build_context(&decoded.entries, leaf).ok()?;
    let projection = Projection::transcript(&context.messages);
    Some((projection.snapshot(), projection.truncated()))
}

#[cfg(test)]
#[path = "observer_transcript_tests.rs"]
mod tests;
