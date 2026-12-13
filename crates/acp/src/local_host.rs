//! The ACP side of the turn scheduler for local sessions: the host that runs
//! queued prompts and wake turns, and the cancel tokens of the turns this
//! connection runs.

use otto_controller::WakeOperation;
use otto_controller::turn_queue::QueuedPrompt;
use otto_controller::turn_scheduler::{BoxFuture, Discard, Queued, RunResult, TurnHost};

use super::*;

/// What `otto_controller::TurnScheduler` calls back for a local session.
pub(super) struct LocalHost {
    pub(super) connection: Weak<Connection>,
    pub(super) controller: Arc<Controller>,
    pub(super) session_id: String,
    pub(super) turn: Arc<ActiveTurn>,
}

fn run_result(reply: &Reply) -> RunResult {
    match reply {
        Ok(value) if value["stopReason"] == "cancelled" => RunResult::Cancelled,
        Ok(_) => RunResult::Completed,
        Err(failure) => RunResult::Error(failure.message.clone()),
    }
}

impl TurnHost for LocalHost {
    /// ACP keeps nothing with a queued prompt.
    type Handle = ();

    fn restored(&self, _prompt: &QueuedPrompt) {}

    /// Runs a queued prompt as plain user text and reports a cancel or an
    /// error as a session message, because the `/queue` request has already
    /// been answered.
    fn run_queued(&self, item: Queued<()>, cancel: CancellationToken) -> BoxFuture<'_, RunResult> {
        Box::pin(async move {
            let Some(connection) = self.connection.upgrade() else {
                return RunResult::Cancelled;
            };
            let _running = self.turn.enter(cancel.clone());
            let reply = connection
                .queued_prompt(
                    &self.session_id,
                    item.text,
                    item.channel,
                    item.origin,
                    None,
                    &cancel,
                )
                .await;
            if let Some(notice) = queued_outcome_notice(&reply) {
                connection.say(&self.session_id, &notice);
            }
            run_result(&reply)
        })
    }

    /// Runs a wake turn without a client request: events are dropped, every
    /// approval is denied, and the reply reaches the client through the wake
    /// reply watcher.
    fn run_wake<'a>(
        &'a self,
        wake: WakeOperation<'a>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, RunResult> {
        Box::pin(async move {
            let _running = self.turn.enter(cancel.clone());
            match self
                .controller
                .run_with_channel(
                    Step::Wake(wake),
                    None,
                    None,
                    &mut |_| {},
                    &cancel,
                    |_| async { ApprovalDecision::Deny },
                )
                .await
            {
                Ok(Stop::Cancelled) => RunResult::Cancelled,
                Ok(Stop::EndTurn) => RunResult::Completed,
                Err(failure) => RunResult::Error(failure.to_string()),
            }
        })
    }

    fn discarded(&self, _handle: (), _reason: Discard) {}

    fn changed(&self) {}

    fn wake_failed(&self, error: &str) {
        eprintln!("acp: wake turn failed: {error}");
    }
}

pub(super) type LocalScheduler = otto_controller::TurnScheduler<LocalHost>;

/// The cancel tokens of one local session's turns, for the requests that must
/// reach a turn without going through the scheduler.
#[derive(Default)]
pub(super) struct ActiveTurn {
    next: AtomicU64,
    /// The turn that runs now: a prompt claim, a queued prompt or a wake turn.
    running: Mutex<Option<(u64, CancellationToken)>>,
    /// Prompts the read loop admitted that wait for the scheduler.
    waiting: Mutex<HashMap<u64, CancellationToken>>,
}

/// Marks a turn as the running one until dropped.
pub(super) struct RunningTurn {
    turn: Arc<ActiveTurn>,
    id: u64,
}

impl Drop for RunningTurn {
    fn drop(&mut self) {
        let mut running = self.turn.running.lock().expect("active turn");
        if running.as_ref().is_some_and(|(id, _)| *id == self.id) {
            *running = None;
        }
    }
}

/// A prompt that waits for the scheduler; removed when dropped.
pub(super) struct WaitingPrompt {
    turn: Arc<ActiveTurn>,
    id: u64,
    token: CancellationToken,
}

impl WaitingPrompt {
    pub(super) fn token(&self) -> &CancellationToken {
        &self.token
    }
}

impl Drop for WaitingPrompt {
    fn drop(&mut self) {
        self.turn
            .waiting
            .lock()
            .expect("active turn")
            .remove(&self.id);
    }
}

impl ActiveTurn {
    pub(super) fn enter(self: &Arc<Self>, token: CancellationToken) -> RunningTurn {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        *self.running.lock().expect("active turn") = Some((id, token));
        RunningTurn {
            turn: Arc::clone(self),
            id,
        }
    }

    /// The token of the turn that runs now, or one that is never cancelled.
    pub(super) fn token(&self) -> CancellationToken {
        self.running
            .lock()
            .expect("active turn")
            .as_ref()
            .map(|(_, token)| token.clone())
            .unwrap_or_default()
    }

    /// Registers a prompt that has not claimed the session yet. The read loop
    /// calls this before spawning the prompt's task, so a `session/cancel`
    /// read next already reaches it.
    pub(super) fn wait(self: &Arc<Self>, parent: &CancellationToken) -> WaitingPrompt {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let token = parent.child_token();
        self.waiting
            .lock()
            .expect("active turn")
            .insert(id, token.clone());
        WaitingPrompt {
            turn: Arc::clone(self),
            id,
            token,
        }
    }

    pub(super) fn cancel_waiting(&self) {
        for token in self.waiting.lock().expect("active turn").values() {
            token.cancel();
        }
    }
}
