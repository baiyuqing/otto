//! Privacy-safe cost summaries derived from the selected request's sections.
//! No prompt text, tool names, paths or caller-provided labels leave this API.

use serde::{Deserialize, Serialize};

use super::context_report::{ContextSection, PromptPartKind, SectionKind};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextCostBreakdown {
    /// Sum of the existing section estimates, not the usage-anchored estimate.
    pub section_tokens: i64,
    pub core_tokens: i64,
    pub workspace_tokens: i64,
    pub capability_tokens: i64,
    /// Prompt portions without a recognized aggregate attribution.
    pub other_prompt_tokens: i64,
    /// Largest schema estimates, descending; contains no tool identifiers.
    pub largest_tools: Vec<ToolCost>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCost {
    pub mcp: bool,
    pub tokens: i64,
}

impl ContextCostBreakdown {
    /// Build from projected or last-sent sections using typed attribution only.
    /// Legacy or unattributed items never acquire a category from their label.
    pub fn from_sections(sections: &[ContextSection]) -> Self {
        let mut result = Self::default();
        for section in sections {
            result.section_tokens = result.section_tokens.saturating_add(section.tokens.max(0));
            for item in &section.items {
                let tokens = item.tokens.max(0);
                match section.kind {
                    SectionKind::SystemPrompt => {
                        let bucket = match item.prompt_kind {
                            Some(
                                PromptPartKind::CoreInstructions | PromptPartKind::DocumentEnd,
                            ) => &mut result.core_tokens,
                            Some(
                                PromptPartKind::WorkspaceInstructions
                                | PromptPartKind::Environment
                                | PromptPartKind::ProjectMemory,
                            ) => &mut result.workspace_tokens,
                            Some(
                                PromptPartKind::CapabilityContext
                                | PromptPartKind::SubagentModels
                                | PromptPartKind::Skills
                                | PromptPartKind::Agents,
                            ) => &mut result.capability_tokens,
                            _ => &mut result.other_prompt_tokens,
                        };
                        *bucket = bucket.saturating_add(tokens);
                    }
                    SectionKind::Tools | SectionKind::McpTools => {
                        result.largest_tools.push(ToolCost {
                            mcp: section.kind == SectionKind::McpTools,
                            tokens,
                        });
                    }
                    _ => {}
                }
            }
        }
        result
            .largest_tools
            .sort_by_key(|tool| std::cmp::Reverse(tool.tokens));
        result.largest_tools.truncate(5);
        result
    }
}

#[cfg(test)]
#[path = "context_cost_tests.rs"]
mod tests;
