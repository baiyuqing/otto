//! Privacy-safe cost summaries derived from the selected request's sections.
//! No prompt text, tool names, paths or caller-provided labels leave this API.

use serde::{Deserialize, Serialize};

use super::context_report::{ContextSection, SectionKind};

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
    /// Build from either projected or last-sent sections. Recognize only fixed
    /// aggregate prompt labels, never interpreting arbitrary labels or text.
    pub fn from_sections(sections: &[ContextSection]) -> Self {
        let mut result = Self::default();
        for section in sections {
            result.section_tokens = result.section_tokens.saturating_add(section.tokens.max(0));
            for item in &section.items {
                let tokens = item.tokens.max(0);
                match section.kind {
                    SectionKind::SystemPrompt => {
                        let bucket = match item.label.as_str() {
                            "Core instructions" | "Document end" => &mut result.core_tokens,
                            "Workspace instructions" | "Environment" => {
                                &mut result.workspace_tokens
                            }
                            "Capability context" | "Sub-agent models" | "Skills" | "Agents" => {
                                &mut result.capability_tokens
                            }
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
        result.largest_tools.sort_by(|a, b| b.tokens.cmp(&a.tokens));
        result.largest_tools.truncate(5);
        result
    }
}

#[cfg(test)]
#[path = "context_cost_tests.rs"]
mod tests;
