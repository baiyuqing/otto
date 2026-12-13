//! Bounded, local projections of the live journal, never of its sidecars.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use otto_core::session::recall::RecallRedaction;
use otto_core::session::recall::{
    CitationSources, Claim, Completeness, HistoryItem, HistoryRole, SourceRef, source_role,
};
use otto_core::session::{PROVIDER_CALL_CUSTOM_TYPE, PiEntry};
use serde::Serialize;

use crate::{Store, store::StoreState};

pub const MAX_QUERY_BYTES: usize = 256;
pub const MAX_READ_REFS: usize = 4;
pub const MAX_RESULT_BYTES: usize = 4096;
const MAX_RESPONSE_ITEMS: usize = 6;
const MAX_PATH_ENTRIES: usize = 8192;
const MAX_SCAN_BYTES: usize = 512 * 1024;
const MAX_SOURCE_BYTES: usize = 16 * 1024;

pub enum Query<'a> {
    Search(&'a str),
    Read(&'a [SourceRef]),
}

#[derive(Default, Serialize)]
pub struct RecallResult {
    pub items: Vec<HistoryItem>,
    pub limited: bool,
}

struct Visible<'a> {
    entry: &'a PiEntry,
    role: HistoryRole,
    turn: Option<&'a str>,
}

impl Visible<'_> {
    fn parts(&self) -> impl Iterator<Item = &str> {
        self.entry
            .message
            .iter()
            .flat_map(|message| {
                message.content_text.as_deref().into_iter().chain(
                    message
                        .content_blocks
                        .iter()
                        .filter(|block| block.type_name == "text")
                        .map(|block| block.text.as_str()),
                )
            })
            .filter(|text| !text.is_empty())
    }

    fn text_bytes(&self) -> usize {
        self.parts()
            .fold(0, |total, text| total.saturating_add(text.len() + 1))
    }

    fn safe_text(&self, redactor: &dyn RecallRedaction) -> Option<String> {
        if self.text_bytes() > MAX_SOURCE_BYTES {
            return None;
        }
        // Scan the whole projected source before slicing, including secrets
        // crossing the eventual excerpt boundary.
        let text = self.parts().collect::<Vec<_>>().join("\n");
        redactor
            .redact_local_recall(&text)
            .filter(|text| !text.trim().is_empty())
    }
}

/// Reverse append order follows the parent chain without cloning payloads or
/// charging any sibling to the active-path cap. Store admission has already
/// validated entry order and bounds the total byte size of this scan.
fn visible_path(state: &StoreState) -> Option<Vec<Visible<'_>>> {
    if state.closed || state.fatal.is_some() {
        return None;
    }
    let mut expected = state.leaf_id.as_deref();
    let mut path = Vec::new();
    let mut edited = HashSet::new();
    let mut visited = 0;
    for entry in state.entries.iter().rev() {
        let Some(id) = expected else {
            break;
        };
        if entry.id != id {
            continue;
        }
        visited += 1;
        if visited > MAX_PATH_ENTRIES {
            return None;
        }
        expected = entry.parent_id.as_deref();
        if let Some(edit) = &entry.context_edit {
            // Withhold the original even if the edit was outside the latest
            // projection or supplied a replacement. Never re-expose it.
            edited.insert(edit.target_id.as_str());
        }
        if entry.type_name == "message"
            && !edited.contains(entry.id.as_str())
            && let Some(message) = &entry.message
            && message.exclude_from_context != Some(true)
            && let Some(role) = source_role(message)
        {
            let item = Visible {
                entry,
                role,
                turn: None,
            };
            if item.parts().next().is_some() {
                path.push(item);
            }
        }
    }
    let mut turn = None;
    for item in path.iter_mut().rev() {
        if matches!(item.role, HistoryRole::User) {
            turn = Some(item.entry.id.as_str());
        }
        item.turn = turn;
    }
    Some(path)
}

impl Store {
    pub fn recall(&self, query: Query<'_>, redactor: &dyn RecallRedaction) -> RecallResult {
        let unavailable = || RecallResult {
            limited: true,
            ..RecallResult::default()
        };
        if !redactor.allows_dynamic_content() {
            return unavailable();
        }
        let Ok(state) = self.lock() else {
            return unavailable();
        };
        let Some(path) = visible_path(&state) else {
            return unavailable();
        };
        let session = &state.header.id;
        let mut result = RecallResult::default();
        let mut remaining = MAX_SCAN_BYTES;
        let mut output = MAX_RESULT_BYTES;
        let append = |result: &mut RecallResult,
                      output: &mut usize,
                      item: &Visible<'_>,
                      source,
                      text: &str,
                      offset,
                      preview| {
            let budget = if preview { 512 } else { 768 };
            let excerpted = excerpt(text, offset, budget.min(*output));
            if excerpted.is_empty() {
                return;
            }
            let completeness = if !preview
                && item
                    .entry
                    .message
                    .as_ref()
                    .is_some_and(|wire| wire.truncated == Some(true))
            {
                Completeness::Truncated
            } else if preview {
                Completeness::Preview
            } else if excerpted.len() < text.len() {
                Completeness::Truncated
            } else {
                Completeness::Complete
            };
            *output -= excerpted.len();
            result.items.push(HistoryItem {
                source,
                turn: item.turn.map(|id| SourceRef::for_entry(session, id)),
                role: item.role,
                text: excerpted.to_owned(),
                completeness,
            });
        };
        match query {
            Query::Search(query) if !query.trim().is_empty() && query.len() <= MAX_QUERY_BYTES => {
                // One literal, case-insensitive Unicode fragment. Punctuation
                // stays significant (paths/ports); no regex or untrusted index.
                let needle = query.trim().to_lowercase();
                for item in path {
                    let bytes = item.text_bytes();
                    if bytes > MAX_SOURCE_BYTES {
                        result.limited = true;
                        continue;
                    }
                    if bytes > remaining {
                        result.limited = true;
                        break;
                    }
                    remaining -= bytes;
                    let Some(text) = item.safe_text(redactor) else {
                        continue;
                    };
                    let Some(offset) = text.to_lowercase().find(&needle) else {
                        continue;
                    };
                    if result.items.len() == MAX_RESPONSE_ITEMS || output == 0 {
                        result.limited = true;
                        break;
                    }
                    // Lowercasing can change byte offsets. Map to the original
                    // UTF-8 text before choosing the surrounding excerpt.
                    let mut lower_bytes = 0;
                    let offset = text
                        .char_indices()
                        .find_map(|(index, ch)| {
                            lower_bytes += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                            (lower_bytes > offset).then_some(index)
                        })
                        .unwrap_or(0);
                    append(
                        &mut result,
                        &mut output,
                        &item,
                        SourceRef::for_entry(session, &item.entry.id),
                        &text,
                        offset,
                        true,
                    );
                }
            }
            Query::Read(refs) if refs.len() <= MAX_READ_REFS => {
                let wanted: BTreeSet<_> = refs.iter().collect();
                let found: BTreeMap<_, _> = path
                    .iter()
                    .filter_map(|item| {
                        let source = SourceRef::for_entry(session, &item.entry.id);
                        wanted.contains(&source).then_some((source, item))
                    })
                    .collect();
                let mut emitted = BTreeSet::new();
                for source in refs {
                    if !emitted.insert(source) {
                        continue;
                    }
                    if let Some(item) = found.get(source)
                        && let Some(text) = item.safe_text(redactor)
                    {
                        append(
                            &mut result,
                            &mut output,
                            item,
                            source.clone(),
                            &text,
                            0,
                            false,
                        );
                    }
                }
            }
            _ => return unavailable(),
        }
        result
    }

    pub(crate) fn recall_citation_sources(
        &self,
        ids: &[String],
        inherited: &[SourceRef],
        redactor: &dyn RecallRedaction,
    ) -> Option<CitationSources> {
        let state = self.lock().ok()?;
        let revision = revision(&state)?.to_owned();
        let path = visible_path(&state)?;
        let ids: HashSet<_> = ids.iter().collect();
        let inherited: BTreeSet<_> = inherited.iter().collect();
        let mut output = CitationSources {
            revision,
            fresh: BTreeMap::new(),
            inherited: BTreeSet::new(),
        };
        let mut remaining = MAX_SCAN_BYTES;
        for item in path {
            let source = SourceRef::for_entry(&state.header.id, &item.entry.id);
            if !ids.contains(&item.entry.id) && !inherited.contains(&source) {
                continue;
            }
            let bytes = item.text_bytes();
            if bytes > MAX_SOURCE_BYTES || bytes > remaining {
                continue;
            }
            remaining -= bytes;
            if item.safe_text(redactor).is_none() {
                continue;
            }
            if ids.contains(&item.entry.id) {
                output.fresh.insert(item.entry.id.clone(), source.clone());
            }
            if inherited.contains(&source) {
                output.inherited.insert(source);
            }
        }
        Some(output)
    }
}

// Local compaction writes its own provider-call diagnostic before commit.
// This metadata does not change the active context or source coverage.
pub(crate) fn revision(state: &StoreState) -> Option<&str> {
    let mut expected = state.leaf_id.as_deref();
    for entry in state.entries.iter().rev() {
        if expected != Some(entry.id.as_str()) {
            continue;
        }
        if entry
            .custom
            .as_ref()
            .is_none_or(|custom| custom.custom_type != PROVIDER_CALL_CUSTOM_TYPE)
        {
            return expected;
        }
        expected = entry.parent_id.as_deref();
    }
    expected
}

pub(crate) fn claims_visible(state: &StoreState, claims: &[Claim], first_kept: &str) -> bool {
    if claims.is_empty() {
        return true;
    }
    let Some(path) = visible_path(state) else {
        return false;
    };
    let Some(anchor) = state
        .entries
        .iter()
        .position(|entry| entry.id == first_kept)
    else {
        return false;
    };
    let covered: HashSet<_> = state.entries[..anchor]
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    let refs: BTreeSet<_> = path
        .iter()
        .filter(|item| {
            covered.contains(item.entry.id.as_str()) && item.text_bytes() <= MAX_SOURCE_BYTES
        })
        .map(|item| SourceRef::for_entry(&state.header.id, &item.entry.id))
        .collect();
    claims
        .iter()
        .flat_map(|claim| claim.refs.iter().chain(&claim.supersedes))
        .all(|reference| refs.contains(reference))
}

fn excerpt(text: &str, offset: usize, bytes: usize) -> &str {
    let start = text.ceil_char_boundary(offset.saturating_sub(96));
    &text[start..text.floor_char_boundary(start.saturating_add(bytes).min(text.len()))]
}
