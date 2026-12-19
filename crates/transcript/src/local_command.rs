//! Human-only local command history. These records are deliberately not messages.
use serde::{Deserialize, Serialize};

pub const LOCAL_COMMAND_CUSTOM_TYPE: &str = "otto.local_command";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalCommandStatus {
    Pending,
    Success,
    Error,
}

/// An append-only observation of one invocation. Later observations with the
/// same id replace its display state, never its persisted history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalCommandReceipt {
    pub id: String,
    pub command: String,
    pub parameters: String,
    pub status: LocalCommandStatus,
    pub summary: String,
    pub output: String,
    pub created_at: String,
    /// Number of conversation messages preceding this invocation.
    pub after_messages: usize,
}

impl LocalCommandReceipt {
    pub fn marker(&self) -> &'static str {
        match self.status {
            LocalCommandStatus::Pending => "!",
            LocalCommandStatus::Success => "✓",
            LocalCommandStatus::Error => "✗",
        }
    }
}

/// Fold observations by invocation id without executing any command.
pub fn fold_local_commands(
    receipts: impl IntoIterator<Item = LocalCommandReceipt>,
) -> Vec<LocalCommandReceipt> {
    let mut folded: Vec<LocalCommandReceipt> = Vec::new();
    for receipt in receipts {
        if let Some(previous) = folded.iter_mut().find(|previous| previous.id == receipt.id) {
            *previous = receipt;
        } else {
            folded.push(receipt);
        }
    }
    folded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(id: &str, status: LocalCommandStatus) -> LocalCommandReceipt {
        LocalCommandReceipt {
            id: id.into(),
            command: "status".into(),
            parameters: String::new(),
            status,
            summary: String::new(),
            output: String::new(),
            created_at: "2026-08-27T12:00:00Z".into(),
            after_messages: 0,
        }
    }

    #[test]
    fn each_status_has_its_own_marker() {
        assert_eq!(receipt("a", LocalCommandStatus::Pending).marker(), "!");
        assert_eq!(receipt("a", LocalCommandStatus::Success).marker(), "✓");
        assert_eq!(receipt("a", LocalCommandStatus::Error).marker(), "✗");
    }

    #[test]
    fn later_observations_replace_earlier_ones_with_the_same_id() {
        let mut done = receipt("a", LocalCommandStatus::Success);
        done.summary = "ok".into();
        let folded = fold_local_commands([
            receipt("a", LocalCommandStatus::Pending),
            receipt("b", LocalCommandStatus::Pending),
            done.clone(),
        ]);
        assert_eq!(folded, [done, receipt("b", LocalCommandStatus::Pending)]);
    }
}
