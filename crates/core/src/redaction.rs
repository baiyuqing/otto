//! The redaction a transcript store applies to local recall text.
//!
//! The implementation lives outside `otto-core` (`otto_redact::redactor::Redactor`),
//! so the `Session` port in `otto-transcript` depends on this trait and not on
//! a concrete redactor.

/// The redaction a session store applies to local recall text.
pub trait RecallRedaction {
    /// Whether exact boundary redaction has a safe replacement. When this is
    /// false the redaction fails closed.
    fn allows_dynamic_content(&self) -> bool;

    /// Sanitizes native record text for a local-only recall projection.
    /// Returns `None` when the text cannot be made safe.
    fn redact_local_recall(&self, text: &str) -> Option<String>;
}
