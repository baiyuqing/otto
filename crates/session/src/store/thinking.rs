//! The session's recorded reasoning effort.

use super::*;

impl Store {
    /// Records the thinking effort for this session. A no-op when unchanged;
    /// the file is created on the first real change so the level survives
    /// resuming the session without requiring a profile-level default.
    pub(crate) fn update_thinking_level(&self, thinking: &str) -> Result<(), PiError> {
        let mut state = self.lock()?;
        state.writable()?;
        let thinking = normalize_session_thinking(thinking)?;
        if state.thinking_level == thinking {
            return Ok(());
        }
        state.ensure_file_fatal()?;

        let timestamp = format_persisted_timestamp(Utc::now(), "thinking level update")?;
        let entry_id = state.new_entry_id("thinking level")?;
        let mut entry = PiEntry::new(
            "thinking_level_change",
            &entry_id,
            state.leaf_id.clone(),
            &timestamp,
        );
        entry.thinking_level_change = Some(PiThinkingLevelChange {
            thinking_level: thinking_to_pi_level(&thinking),
        });
        state.append_entry(entry, entry_id)?;
        state.thinking_level = thinking;
        state.thinking_recorded = true;
        Ok(())
    }

    /// Records the reasoning effort the session runs with, without creating
    /// the file: a store that has none queues it for file creation, which
    /// writes it after the runtime entry. A no-op when that level is already
    /// on record. Unlike [`Store::update_thinking_level`], a level equal to
    /// the unrecorded default is still recorded.
    pub(crate) fn record_thinking_level(&self, thinking: &str) -> Result<(), PiError> {
        let mut state = self.lock()?;
        state.writable()?;
        let thinking = normalize_session_thinking(thinking)?;
        if state.thinking_recorded && state.thinking_level == thinking {
            return Ok(());
        }
        if state.file.is_none() {
            state.thinking_level = thinking;
            state.thinking_recorded = true;
            state.initial_thinking_pending = true;
            return Ok(());
        }
        let timestamp = format_persisted_timestamp(Utc::now(), "thinking level update")?;
        let entry_id = state.new_entry_id("thinking level")?;
        let mut entry = PiEntry::new(
            "thinking_level_change",
            &entry_id,
            state.leaf_id.clone(),
            &timestamp,
        );
        entry.thinking_level_change = Some(PiThinkingLevelChange {
            thinking_level: thinking_to_pi_level(&thinking),
        });
        state.append_entry(entry, entry_id)?;
        state.thinking_level = thinking;
        state.thinking_recorded = true;
        Ok(())
    }

    /// The recorded reasoning effort, or `None` when the session has none.
    pub fn recorded_thinking_level(&self) -> Option<String> {
        let state = self.lock().ok()?;
        state
            .thinking_recorded
            .then(|| state.thinking_level.clone())
    }
}
