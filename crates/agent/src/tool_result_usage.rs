//! Counts typed tool-result blocks in the guarded ordinary request, not wire tokens.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use otto_core::diagnostics::ToolResultUsage;
use otto_core::model::{BlockType, Role};
use otto_core::provider::Request;

const MAX_NAMED_TOOLS: usize = 32;
const MAX_TOOL_NAME_BYTES: usize = 128;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ResultId {
    Operation(String),
    MessageBlock(String, usize),
}

#[derive(Default)]
pub(super) struct ToolResultTracker {
    previous: BTreeSet<ResultId>,
}

impl ToolResultTracker {
    pub(super) fn record(&mut self, request: &Request) -> Vec<ToolResultUsage> {
        let registered: HashSet<&str> = request
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        let mut groups: BTreeMap<Option<&str>, ToolResultUsage> = BTreeMap::new();
        let mut current = BTreeSet::new();
        let mut named = 0;
        for message in request
            .messages
            .iter()
            .filter(|message| message.role == Role::Tool)
        {
            for (index, block) in message.blocks.iter().enumerate() {
                if block.block_type != BlockType::ToolResult {
                    continue;
                }
                let id = block
                    .operation_metadata
                    .as_ref()
                    .and_then(|metadata| metadata.operation_id.as_ref())
                    .map(|id| ResultId::Operation(id.as_str().to_owned()))
                    .or_else(|| {
                        (!message.id.is_empty())
                            .then(|| ResultId::MessageBlock(message.id.clone(), index))
                    });
                let repeated = id.is_some_and(|id| {
                    let repeated = self.previous.contains(&id);
                    current.insert(id);
                    repeated
                });
                let name = block.tool_name.as_str();
                let mut name = (registered.contains(name)
                    && !name.is_empty()
                    && name.len() <= MAX_TOOL_NAME_BYTES
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
                .then_some(name);
                if name.is_some() && !groups.contains_key(&name) {
                    if named < MAX_NAMED_TOOLS {
                        named += 1;
                    } else {
                        name = None;
                    }
                }
                let usage = groups.entry(name).or_insert_with(|| ToolResultUsage {
                    tool: name.map(str::to_owned),
                    blocks: 0,
                    text_bytes: 0,
                    repeated_blocks: 0,
                    repeated_text_bytes: 0,
                });
                usage.blocks += 1;
                usage.text_bytes += block.text.len();
                if repeated {
                    usage.repeated_blocks += 1;
                    usage.repeated_text_bytes += block.text.len();
                }
            }
        }
        self.previous = current;
        groups.into_values().collect()
    }
}

#[cfg(test)]
mod tests;
