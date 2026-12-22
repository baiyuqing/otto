//! Claude output budgets reuse the canonical model catalog; unknown IDs never
//! inherit a guessed family limit.
use otto_model_catalog::ModelLimits;

const INITIAL_TOKENS: u32 = 16_384;
/// Thinking counts toward `max_tokens`, so `xhigh` and `max` start higher.
const EXTENDED_EFFORT_INITIAL_TOKENS: u32 = 65_536;
const UNKNOWN_TOKENS: u32 = 4_096;

/// The two effort levels above `high`.
pub(super) fn is_extended_effort(effort: &str) -> bool {
    matches!(effort, "xhigh" | "max")
}

#[derive(Debug, Clone, Copy)]
pub struct OutputBudget {
    pub initial: u32,
    pub ceiling: u32,
}
impl OutputBudget {
    pub fn for_model(model: &str) -> Self {
        let model = model.strip_prefix("anthropic/").unwrap_or(model);
        let limits = ModelLimits::for_model(&format!("anthropic/{model}"));
        let ceiling = u32::try_from(limits.max_output_tokens)
            .ok()
            .filter(|limit| limits.known && *limit > 0)
            .unwrap_or(UNKNOWN_TOKENS);
        Self {
            initial: INITIAL_TOKENS.min(ceiling),
            ceiling,
        }
    }
    /// [`Self::for_model`] with the initial budget of the requested effort.
    pub fn for_request(model: &str, effort: &str) -> Self {
        let mut budget = Self::for_model(model);
        if is_extended_effort(effort) {
            budget.initial = EXTENDED_EFFORT_INITIAL_TOKENS.min(budget.ceiling);
        }
        budget
    }
    /// Every recovery grows strictly, at most doubling, never past the known
    /// model ceiling. An unknown model's fallback is also its ceiling.
    pub fn grow(self, current: u32) -> Option<u32> {
        (current > 0 && current < self.ceiling).then(|| current.saturating_mul(2).min(self.ceiling))
    }
}
