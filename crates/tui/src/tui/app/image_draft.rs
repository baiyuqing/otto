//! Client-side attachments, independent of editable text and its recall history.

use super::*;
use crossterm::event::{KeyEventKind, KeyModifiers};
use otto_core::model::Block;
use std::path::Path;

const MAX_IMAGES: usize = 4;

impl App {
    pub(super) fn image_draft_key(&mut self, key: KeyEvent, backend: &Backend<'_>) -> bool {
        if key.kind != KeyEventKind::Press {
            return false;
        }
        match (key.code, key.modifiers) {
            (KeyCode::F(8), KeyModifiers::NONE) | (KeyCode::Char('v'), KeyModifiers::CONTROL)
                if cfg!(target_os = "macos") =>
            {
                self.add_image(super::super::image_input::clipboard);
            }
            (KeyCode::F(9), KeyModifiers::NONE) => {
                self.draft_images.pop();
            }
            (KeyCode::Char(n @ '1'..='4'), KeyModifiers::ALT) if !self.draft_images.is_empty() => {
                let index = n as usize - '1' as usize;
                if index < self.draft_images.len() {
                    self.draft_images.remove(index);
                }
            }
            (KeyCode::Backspace, KeyModifiers::NONE)
                if self.composer.cursor == 0 && !self.draft_images.is_empty() =>
            {
                self.draft_images.pop();
            }
            (KeyCode::F(10), KeyModifiers::NONE) => self.attach_drop(backend),
            _ => return false,
        }
        true
    }

    // Pasting and dropping both produce terminal text. Never read a path on paste.
    fn attach_drop(&mut self, backend: &Backend<'_>) {
        let end = self.composer.cursor;
        let prefix: String = self.composer.input[..end].iter().collect();
        let Some((start, path)) = dropped_path(&prefix) else {
            self.show_composer_notice(
                "Drop an absolute PNG/JPEG path before the cursor, then press F10.",
            );
            return;
        };
        if self.add_file(backend, &path) {
            self.composer.remove_before_cursor(start);
            self.composer_notice = None;
        }
    }

    fn add_file(&mut self, backend: &Backend<'_>, path: &str) -> bool {
        self.add_image(|| {
            super::super::image_input::file(Path::new(path), |absolute| match backend {
                Backend::Local(controller) => controller.can_read_image_attachment(absolute),
                Backend::Attach(remote) => remote.can_read_image_attachment(absolute),
            })
        })
    }

    pub(super) fn attach_image_command(&mut self, backend: &Backend<'_>, text: &str) -> bool {
        let (command, argument) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        if command != "/attach-image" {
            return false;
        }
        let argument = argument.trim();
        if argument.is_empty() {
            self.push_system("Usage: /attach-image <PNG or JPEG path>");
        } else if self.add_file(backend, argument) {
            self.composer.edit(Edit::Clear);
        }
        true
    }

    fn add_image(&mut self, load: impl FnOnce() -> Result<Block, String>) -> bool {
        if self.draft_images.len() >= MAX_IMAGES {
            self.push_system("Up to four images per prompt. Press F9 to remove the last one.");
            return false;
        }
        match load() {
            Ok(image) => {
                self.draft_images.push(image);
                true
            }
            Err(error) => {
                self.push_system(error);
                false
            }
        }
    }

    pub(super) fn submit_image_draft(&mut self) -> Option<Action> {
        if !self.connected
            || self.busy()
            || self.has_writes()
            || self.queued_input.is_queued()
            || self.queued_steer.is_some()
        {
            self.push_system(
                "Images can only be sent in a new turn. Draft retained; retry when Otto is idle.",
            );
        } else {
            return Some(Action::ImagePrompt);
        }
        None
    }
}

/// Recognize one terminal-quoted or space-escaped path, never shell syntax.
/// The start offset uses characters, like the composer, not UTF-8 bytes.
pub(super) fn dropped_path(prefix: &str) -> Option<(usize, String)> {
    let value = prefix.trim_end_matches(' ');
    let line = value.rsplit('\n').next()?;
    let (start, raw) = if let Some(quote @ ('\'' | '"')) = line.chars().last() {
        let before = line.strip_suffix(quote)?;
        let (head, path) = before.rsplit_once(quote)?;
        (head.len(), path)
    } else {
        let start = line.rfind(" /").map_or(0, |index| index + 1);
        (start, &line[start..])
    };
    if !raw.starts_with('/') || raw.chars().any(char::is_control) {
        return None;
    }
    let extension = Path::new(raw).extension()?.to_str()?;
    if !["png", "jpg", "jpeg"]
        .iter()
        .any(|ext| extension.eq_ignore_ascii_case(ext))
    {
        return None;
    }
    let start = value[..value.len() - line.len() + start].chars().count();
    Some((start, raw.replace("\\ ", " ")))
}

#[cfg(test)]
mod key_tests;
