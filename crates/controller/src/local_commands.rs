//! Human command receipts: independent of the agent transcript and observations.
use super::Controller;
use super::management::{ManagementError, ManagementErrorKind, Reply, Request};
use otto_redact::redactor::Redactor;
use otto_transcript::Session;
use otto_transcript::local_command::{LocalCommandReceipt, LocalCommandStatus};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_INVOCATION: AtomicU64 = AtomicU64::new(1);

impl Controller {
    /// Execute `/remember`, including usage errors, without a model turn.
    pub fn memory_command(&self, name: &str, args: &str) -> Result<Reply, ManagementError> {
        if name != "remember" {
            return Err(ManagementError::new(
                ManagementErrorKind::Invalid,
                "not a memory command",
            ));
        }
        match Request::parse(name, args) {
            Ok(request) => self.management_typed(request),
            Err(usage) => {
                let mut receipt = self.begin_local_command(&format!("/{name}"), args)?;
                receipt.status = LocalCommandStatus::Error;
                receipt.summary = "invalid command".into();
                receipt.output = usage.clone();
                self.record_local_command(&receipt)?;
                Err(ManagementError::new(ManagementErrorKind::Invalid, usage))
            }
        }
    }

    pub(super) fn receipt_management(&self, request: Request) -> Result<Reply, ManagementError> {
        let (command, parameters) = request_metadata(&request);
        let mut receipt = self.begin_local_command(command, &parameters)?;
        let result = self.management_unrecorded(request);
        match &result {
            Ok(reply) => {
                receipt.status = LocalCommandStatus::Success;
                receipt.summary = reply_summary(reply);
                if let Reply::MemoryServiceResult { status, .. } = reply {
                    receipt.status = status.clone();
                }
                if matches!(reply, Reply::Usage(_)) {
                    receipt.status = LocalCommandStatus::Error;
                }
            }
            Err(error) => {
                receipt.status = LocalCommandStatus::Error;
                receipt.summary = "command failed".into();
                receipt.output = error.message.clone();
            }
        }
        self.record_local_command(&receipt)?;
        result
    }

    fn begin_local_command(
        &self,
        command: &str,
        parameters: &str,
    ) -> Result<LocalCommandReceipt, ManagementError> {
        let now = chrono::Utc::now();
        let receipt = LocalCommandReceipt {
            id: format!(
                "{}-{}",
                now.timestamp_micros(),
                NEXT_INVOCATION.fetch_add(1, Ordering::Relaxed)
            ),
            command: command.into(),
            parameters: parameters.into(),
            status: LocalCommandStatus::Pending,
            summary: "outcome pending; reconcile before retrying".into(),
            output: String::new(),
            created_at: now.to_rfc3339(),
            after_messages: self
                .current_session_opt()
                .map_or(0, |session| session.messages().len()),
        };
        self.record_local_command(&receipt)?;
        Ok(receipt)
    }

    fn record_local_command(&self, receipt: &LocalCommandReceipt) -> Result<(), ManagementError> {
        let fail = |message| ManagementError::new(ManagementErrorKind::Internal, message);
        if !self.dynamic_content_available() {
            return Err(fail("local command recording unavailable".into()));
        }
        let session = self
            .current_session_opt()
            .ok_or_else(|| fail("session is closed".into()))?;
        let encoded = serde_json::to_string(receipt).map_err(|error| fail(error.to_string()))?;
        let safe = Redactor::new(&self.builder.secret_values(None))
            .redact_record_json(&encoded)
            .get()
            .to_owned();
        session
            .handle()
            .append_local_command(&safe)
            .map_err(|error| {
                fail(format!(
                    "receipt persistence failed; reconcile before retrying: {error}"
                ))
            })
    }
}

pub(super) fn is_memory_request(request: &Request) -> bool {
    matches!(request, Request::Remember { .. })
}

fn request_metadata(request: &Request) -> (&'static str, String) {
    // Explicitly omit the text: a receipt must not preserve a second copy of
    // a remembered record's text.
    match request {
        Request::Remember {
            scope, kind, key, ..
        } => (
            "/remember",
            format!("scope={scope:?} kind={kind} key={key}"),
        ),
        _ => ("/remember", String::new()),
    }
}

fn reply_summary(reply: &Reply) -> String {
    match reply {
        Reply::MemoryServiceResult { text, .. } | Reply::Notice(text) => text.clone(),
        Reply::Usage(_) => "invalid command".into(),
        _ => "completed".into(),
    }
}
