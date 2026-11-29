//! The input the composer submitted while a turn or a write was in progress
//! and that is delivered when the session is idle again.

/// At most one input waits. Each variant carries only the data that kind of
/// input has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum QueuedInput {
    #[default]
    None,
    /// A slash command, dispatched like a typed line when delivered.
    Command(String),
    /// A prompt without a local input record.
    Prompt(String),
    /// A prompt with a local input record (`prepare_input`); the record is
    /// updated when the prompt starts or is withdrawn.
    LocalPrompt { text: String, input_id: String },
}

impl QueuedInput {
    /// The queued value for `text`: a slash command, or a prompt that has a
    /// local input record when `input_id` is given.
    pub(crate) fn new(text: String, input_id: Option<String>) -> Self {
        match input_id {
            Some(input_id) => Self::LocalPrompt { text, input_id },
            None if text.starts_with('/') => Self::Command(text),
            None => Self::Prompt(text),
        }
    }

    pub(crate) fn is_queued(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// Whether delivering the value starts a model turn (not a slash command).
    pub(crate) fn is_prompt(&self) -> bool {
        matches!(self, Self::Prompt(_) | Self::LocalPrompt { .. })
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Command(text) | Self::Prompt(text) | Self::LocalPrompt { text, .. } => Some(text),
        }
    }

    pub(crate) fn local_input_id(&self) -> Option<&str> {
        match self {
            Self::LocalPrompt { input_id, .. } => Some(input_id),
            _ => None,
        }
    }

    /// Queues `text`, replacing any value.
    pub(crate) fn queue(&mut self, text: String, input_id: Option<String>) {
        *self = Self::new(text, input_id);
    }

    /// Removes and returns the value for delivery.
    pub(crate) fn take(&mut self) -> Self {
        std::mem::take(self)
    }

    /// Drops the value and returns its local input id, if it had one.
    pub(crate) fn withdraw(&mut self) -> Option<String> {
        match self.take() {
            Self::LocalPrompt { input_id, .. } => Some(input_id),
            _ => None,
        }
    }

    /// Drops the value when the session changes.
    pub(crate) fn clear(&mut self) {
        *self = Self::None;
    }
}
