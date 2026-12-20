//! Durable delivery receipt and task state.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptState {
    Prepared,
    Applying,
    Started,
    Unknown,
}

impl ReceiptState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Applying => "applying",
            Self::Started => "started",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "prepared" => Ok(Self::Prepared),
            "applying" => Ok(Self::Applying),
            "started" => Ok(Self::Started),
            "unknown" => Ok(Self::Unknown),
            _ => Err("delivery receipt state is invalid".into()),
        }
    }
}

/// Immutable facts committed before a delivery may mutate Git metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptBinding {
    pub approval_id: String,
    pub source_workspace: String,
    pub target_repository: String,
    pub target_common_dir: String,
    pub worktree: String,
    pub branch: String,
    pub base: String,
    pub handoff_digest: String,
}

impl ReceiptBinding {
    pub(crate) fn valid(&self) -> bool {
        !self.approval_id.is_empty()
            && !self.source_workspace.is_empty()
            && Path::new(&self.target_repository).is_absolute()
            && Path::new(&self.target_common_dir).is_absolute()
            && Path::new(&self.worktree).is_absolute()
            && validate_branch(&self.branch).is_ok()
            && valid_object_id(&self.base)
            && self.handoff_digest.len() == 64
            && self
                .handoff_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredReceipt {
    pub binding: ReceiptBinding,
    pub state: ReceiptState,
}

/// Terminal and in-progress state for the target-only delivery runner. This
/// deliberately lives outside the ordinary sub-agent task schema: a delivery
/// may retain a worktree for inspection after failure and cannot be replayed
/// from an interrupted effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Succeeded,
    Failed,
    Canceled,
    Unknown,
}

impl TaskState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "canceled" => Ok(Self::Canceled),
            "unknown" => Ok(Self::Unknown),
            _ => Err("delivery task state is invalid".into()),
        }
    }

    pub fn terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTask {
    pub approval_id: String,
    pub source_session: String,
    pub target_session: String,
    pub worktree: String,
    pub state: TaskState,
    pub result: String,
    pub error: String,
    pub source_notified: bool,
}

#[cfg(test)]
mod binding_tests;
