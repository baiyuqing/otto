//! The dispatch of the management requests: `/remember` is recorded as a
//! local command receipt, the other requests report text, as `/skill`,
//! `/mcp`, `/timers` and `/tasks` print it.

use super::{ManagementError, ManagementErrorKind, Reply, Request};
use crate::app::Controller;

impl Controller {
    /// [`Self::management`] with a typed error, for frontends that map the
    /// failure category rather than print it.
    pub fn management_typed(&self, request: Request) -> Result<Reply, ManagementError> {
        if super::super::local_commands::is_memory_request(&request) {
            return self.receipt_management(request);
        }
        self.management_unrecorded(request)
    }

    pub(in crate::app) fn management_unrecorded(
        &self,
        request: Request,
    ) -> Result<Reply, ManagementError> {
        match request {
            Request::Remember {
                scope,
                kind,
                key,
                text,
            } => self
                .remember_with_service(&scope, kind, key, text)
                .map_err(|message| ManagementError::new(ManagementErrorKind::Internal, message)),
            request => self
                .other_request(request)
                .map_err(|message| ManagementError::new(ManagementErrorKind::Internal, message)),
        }
    }
}
