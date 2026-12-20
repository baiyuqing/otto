//! Session-local inputs waiting for an idle turn. Never restored automatically.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum QueuedItem {
    #[default]
    None,
    Command(String),
    Prompt(String),
    LocalPrompt {
        text: String,
        input_id: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct QueuedInput(std::collections::VecDeque<QueuedItem>);

impl QueuedInput {
    fn item(text: String, input_id: Option<String>) -> QueuedItem {
        match input_id {
            Some(input_id) => QueuedItem::LocalPrompt { text, input_id },
            None if text.starts_with('/') => QueuedItem::Command(text),
            None => QueuedItem::Prompt(text),
        }
    }
    pub(crate) fn items(&self) -> impl Iterator<Item = &QueuedItem> {
        self.0.iter()
    }
    pub(crate) fn is_queued(&self) -> bool {
        !self.0.is_empty()
    }
    pub(crate) fn is_prompt(&self) -> bool {
        matches!(
            self.0.front(),
            Some(QueuedItem::Prompt(_) | QueuedItem::LocalPrompt { .. })
        )
    }
    #[cfg(test)]
    pub(crate) fn text(&self) -> Option<&str> {
        match self.0.front()? {
            QueuedItem::None => None,
            QueuedItem::Command(text)
            | QueuedItem::Prompt(text)
            | QueuedItem::LocalPrompt { text, .. } => Some(text),
        }
    }
    pub(crate) fn local_input_id(&self) -> Option<&str> {
        match self.0.front()? {
            QueuedItem::LocalPrompt { input_id, .. } => Some(input_id),
            _ => None,
        }
    }
    pub(crate) fn contains_id(&self, id: &str) -> bool {
        self.0
            .iter()
            .any(|item| matches!(item, QueuedItem::LocalPrompt { input_id, .. } if input_id == id))
    }
    pub(crate) fn queue(&mut self, text: String, input_id: Option<String>) {
        self.0.push_back(Self::item(text, input_id));
    }
    pub(crate) fn queue_first(&mut self, text: String, input_id: Option<String>) {
        self.0.push_front(Self::item(text, input_id));
    }
    pub(crate) fn take(&mut self) -> QueuedItem {
        self.0.pop_front().unwrap_or_default()
    }
    pub(crate) fn withdraw(&mut self) -> Option<String> {
        match self.take() {
            QueuedItem::LocalPrompt { input_id, .. } => Some(input_id),
            _ => None,
        }
    }
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests;
