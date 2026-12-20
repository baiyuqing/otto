//! Compare final wire sections without retaining text or emitting digests.
//! Only process-keyed fingerprints and lengths survive the current attempt.
use std::collections::{VecDeque, hash_map::RandomState};
use std::hash::BuildHasher;
use std::sync::Mutex;

use otto_core::diagnostics::{PrefixChange, PromptPrefix};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Deserialize)]
struct Sections<'a> {
    #[serde(borrow)]
    instructions: Option<&'a RawValue>,
    #[serde(borrow)]
    tools: Option<&'a RawValue>,
    #[serde(borrow)]
    reasoning: Option<&'a RawValue>,
    #[serde(borrow)]
    input: Option<Vec<&'a RawValue>>,
}
struct Snapshot {
    settings: u64,
    instructions: u64,
    tools: u64,
    items: Vec<(u64, usize)>,
}
impl Snapshot {
    fn compare(&self, next: &Self) -> PromptPrefix {
        let mut report = PromptPrefix {
            change: PrefixChange::Identical,
            matching_input_items: 0,
            matching_input_bytes: 0,
            input_items: next.items.len(),
        };
        report.change = if self.settings != next.settings {
            PrefixChange::Settings
        } else if self.instructions != next.instructions {
            PrefixChange::Instructions
        } else if self.tools != next.tools {
            PrefixChange::Tools
        } else {
            for (before, after) in self.items.iter().zip(&next.items) {
                if before != after {
                    report.change = PrefixChange::Input;
                    return report;
                }
                report.matching_input_items += 1;
                report.matching_input_bytes += after.1;
            }
            match next.items.len().cmp(&self.items.len()) {
                std::cmp::Ordering::Equal => PrefixChange::Identical,
                std::cmp::Ordering::Less => PrefixChange::Truncate,
                std::cmp::Ordering::Greater => PrefixChange::Append,
            }
        };
        report
    }
}

#[derive(Default)]
pub(super) struct Tracker {
    salt: RandomState,
    history: Mutex<VecDeque<(u64, Snapshot)>>,
}
impl Tracker {
    pub(super) fn compare(&self, key: &str, model: &str, body: &[u8]) -> Option<PromptPrefix> {
        let key = self.salt.hash_one((key, model));
        let sections: Sections<'_> = serde_json::from_slice(body).ok()?;
        let hash = |value: Option<&RawValue>| self.salt.hash_one(value.map(RawValue::get));
        let items = sections.input.unwrap_or_default();
        // Never compare across a skipped oversize request.
        if items.len() > 4096 {
            self.history.lock().ok()?.retain(|(id, _)| *id != key);
            return None;
        }
        let next = Snapshot {
            instructions: hash(sections.instructions),
            tools: hash(sections.tools),
            settings: hash(sections.reasoning),
            items: items
                .into_iter()
                .map(|item| (hash(Some(item)), item.get().len()))
                .collect(),
        };
        let mut history = self.history.lock().ok()?;
        let previous = history
            .iter()
            .position(|(id, _)| *id == key)
            .and_then(|i| history.remove(i));
        let diff = previous.map(|(_, prev)| prev.compare(&next));
        if history.len() >= 16 {
            history.pop_front();
        }
        history.push_back((key, next));
        diff
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn final_wire_comparison_is_scoped_and_reports_only_lengths_and_classification() {
        let tracker = Tracker::default();
        let body = br#"{"instructions":"private fixture","input":[{"x":1}]}"#;
        let grew = br#"{"instructions":"private fixture","input":[{"x":1},{"x":2}]}"#;
        assert!(tracker.compare("a", "m", body).is_none());
        assert!(tracker.compare("b", "m", grew).is_none());
        assert!(tracker.compare("a", "n", grew).is_none());
        let report = tracker.compare("a", "m", grew).unwrap();
        assert_eq!(
            (
                report.change,
                report.matching_input_items,
                report.matching_input_bytes
            ),
            (PrefixChange::Append, 1, 7)
        );
        assert!(!serde_json::to_string(&report).unwrap().contains("private"));
        assert_eq!(
            tracker.compare("a", "m", grew).unwrap().change,
            PrefixChange::Identical
        );
        assert_eq!(
            tracker.compare("a", "m", body).unwrap().change,
            PrefixChange::Truncate
        );
        assert_eq!(
            tracker
                .compare(
                    "a",
                    "m",
                    br#"{"instructions":"private fixture","input":[{"x":3}]}"#
                )
                .unwrap()
                .change,
            PrefixChange::Input
        );
        assert_eq!(
            tracker
                .compare(
                    "a",
                    "m",
                    br#"{"tools":[],"instructions":"private fixture"}"#
                )
                .unwrap()
                .change,
            PrefixChange::Tools
        );
        assert_eq!(
            tracker
                .compare("a", "m", br#"{"tools":[],"instructions":"changed"}"#)
                .unwrap()
                .change,
            PrefixChange::Instructions
        );
    }
}

#[cfg(test)]
mod history_tests;
