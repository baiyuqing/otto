//! Resources that live as long as one session, not as long as one runner.
//!
//! A [`super::builder::Runner`] is rebuilt for a profile, model or thinking
//! switch and for the background MCP swap; the session stays. The sub-agent
//! task registry, the notification inbox, the timer registry, the bash output
//! logs and the connected MCP servers belong
//! to the session, are created once by the first runner build
//! ([`Builder::session_resources`]) and are borrowed by every later runner.
//!
//! Ownership rule: a runner never closes a session resource. Resources end
//! through [`SharedSession::close`] (the session is discarded) or
//! [`SharedSession::close_resources`] (process exit and `/new`/`/load`
//! teardown that awaits the shutdown).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use otto_core::inbox::Inbox;
use otto_turn_limits::budget::SessionBudgetCell;

use super::builder::SharedSession;
use otto_schedule::remind::Reminders;
use otto_subagent::tasks::Tasks;

mod construction;
mod session_mcp;

pub(crate) use session_mcp::SessionMcp;

/// How long [`SharedSession::close_resources`] waits for MCP clients to exit.
const MCP_CLOSE_WAIT: Duration = Duration::from_secs(5);

/// The resources of one session. See the module documentation.
pub(crate) struct SessionResources {
    /// The parent's notification inbox: sub-agent reports, timers, recovery
    /// notices. Persisted as
    /// `<session>.inbox.json` when the session has a file.
    notifications: Arc<Inbox>,
    /// The sub-agent task registry; absent when sub-agents are off.
    tasks: Option<Arc<Tasks>>,
    /// The timer registry; absent when sub-agents are off.
    reminders: Option<Arc<Reminders>>,
    /// The session's most recent root turn budget. Held here, not by a
    /// runner, so a runner rebuilt for a model switch keeps it. In memory
    /// only: a new process starts with no root.
    budget: Arc<SessionBudgetCell>,
    /// Connected once, by the first runner build that connects MCP.
    mcp: tokio::sync::OnceCell<SessionMcp>,
    closed: AtomicBool,
}

impl SessionResources {
    pub(crate) fn notifications(&self) -> &Arc<Inbox> {
        &self.notifications
    }

    pub(crate) fn tasks(&self) -> Option<&Arc<Tasks>> {
        self.tasks.as_ref()
    }

    pub(crate) fn reminders(&self) -> Option<&Arc<Reminders>> {
        self.reminders.as_ref()
    }

    pub(crate) fn budget(&self) -> &Arc<SessionBudgetCell> {
        &self.budget
    }

    pub(crate) fn mcp(&self) -> Option<&SessionMcp> {
        self.mcp.get()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Stops background work without waiting: the
    /// sub-agent tasks (their cancel tokens fire), the timers, and, when a
    /// Tokio runtime is present, the MCP servers. Idempotent.
    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(tasks) = &self.tasks {
            tasks.close();
        }
        if let Some(reminders) = &self.reminders {
            reminders.stop();
        }
        if let (Some(mcp), Ok(runtime)) = (self.mcp.get(), tokio::runtime::Handle::try_current()) {
            let servers = Arc::clone(&mcp.servers);
            runtime.spawn(async move { servers.close().await });
        }
    }

    /// Waits for MCP clients to close, up to [`MCP_CLOSE_WAIT`].
    async fn wait_closed(&self) {
        if let Some(mcp) = self.mcp.get() {
            let _ = tokio::time::timeout(MCP_CLOSE_WAIT, mcp.servers.close()).await;
        }
    }

    /// Sets the MCP servers of a scripted test session; ignored when set.
    #[cfg(test)]
    pub(crate) fn set_test_mcp(&self, servers: Arc<otto_mcp::Servers>) {
        let _ = self.mcp.set(SessionMcp {
            servers,
            connected: Vec::new(),
        });
    }

    /// Resources for a scripted test runner built around `tasks`, whose roots
    /// measure active time with `clock`.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn for_tests_with_clock(
        tasks: Option<Arc<Tasks>>,
        clock: otto_turn_limits::budget::SharedClock,
    ) -> Arc<Self> {
        let notifications = match &tasks {
            Some(tasks) => Arc::clone(tasks.notifications_inbox()),
            None => Arc::new(Inbox::default()),
        };
        let reminders = tasks
            .as_ref()
            .map(|_| Arc::new(Reminders::new(notifications.clone())));
        Arc::new(Self {
            notifications,
            tasks,
            reminders,
            budget: Arc::new(SessionBudgetCell::new(clock)),
            mcp: tokio::sync::OnceCell::new(),
            closed: AtomicBool::new(false),
        })
    }
}

impl SharedSession {
    /// Stops the session's background work and waits for it to finish: the
    /// MCP clients close (bounded).
    /// Idempotent. Does not touch the transcript or the hook state; the owner
    /// that discards the session also calls [`SharedSession::close`].
    pub async fn close_resources(&self) {
        if let Some(resources) = self.resources() {
            resources.close();
            resources.wait_closed().await;
        }
    }

    /// Stops the resources without waiting (see [`SessionResources::close`]).
    pub(crate) fn stop_resources(&self) {
        if let Some(resources) = self.resources() {
            resources.close();
        }
    }
}
#[cfg(test)]
mod construction_tests;
