//! The driver: the service API (submit, get, list, decide, stop) and the
//! loop that executes one run through an [`Executor`].
//!
//! Recovery rules after a crash, per leaf node still `Running` in the
//! stored state (the attempt journal is written before an effect starts):
//! - no journal entry: the effect never started, so the same attempt runs
//!   again with the same idempotency key;
//! - a finished journal entry: its recorded outcome is applied;
//! - an open journal entry: the effect may have happened. A `ReadOnly`,
//!   `Idempotent` or `IdempotentWithKey` attempt is replayed with the same
//!   key; any other is recorded `Interrupted` and the run pauses for a
//!   human decision.

use crate::engine::{self, Attempt, Command, Decided, Decision, Outcome, Work};
use crate::store::{AttemptRecord, Error, NewRun, Result, Run, Store, Submitted};
use crate::validate::Bundle;
use otto_core::model::RetrySafety;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

// SECTION: ports

/// Runs one leaf attempt. Composed by the controller: agent attempts run a
/// sub-agent, tool attempts call a registered tool.
#[async_trait::async_trait]
pub trait Executor: Send + Sync {
    /// The declared retry safety of the attempt's effect. Agent attempts
    /// of an agent that cannot write are `ReadOnly`; tools report their
    /// own declaration; an unknown tool is `NonIdempotent`.
    fn safety(&self, work: &Work) -> RetrySafety;

    /// Runs the attempt until it ends, `cancel` fires, or its timeout.
    /// Must map every failure into an [`Outcome`], never panic.
    async fn execute(&self, run: &Run, attempt: &Attempt, cancel: &CancellationToken) -> Outcome;
}

/// Receives the gates a run opens, so a frontend can present them.
pub trait Notifier: Send + Sync {
    fn gate(&self, run: &Run, node: &str, prompt: &str);
    fn finished(&self, run: &Run);
}

/// A notifier that does nothing.
pub struct Silent;

impl Notifier for Silent {
    fn gate(&self, _: &Run, _: &str, _: &str) {}
    fn finished(&self, _: &Run) {}
}

/// The clock, injectable for tests.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }
}

// SECTION: service

/// How long a lease lasts without a heartbeat.
pub const LEASE_MS: i64 = 30_000;
/// How often a driving process renews its leases.
pub const HEARTBEAT: Duration = Duration::from_secs(10);

/// A submit request.
pub struct Submit {
    pub bundle: Bundle,
    pub parameters: BTreeMap<String, String>,
    /// Empty for none. With a key, a repeated identical submit returns the
    /// original run and a different one is a conflict.
    pub idempotency_key: String,
}

/// The workflow service of one workspace.
pub struct Service {
    pub store: Arc<dyn Store>,
    pub clock: Arc<dyn Clock>,
    pub workspace: String,
    /// This process's owner id for leases.
    pub owner: String,
}

/// The digest of a submit request: the definition and parameters.
pub fn request_digest(bundle: &Bundle, parameters: &BTreeMap<String, String>) -> String {
    use sha2::Digest;
    let body = serde_json::json!({ "bundle": bundle, "parameters": parameters });
    let hash = sha2::Sha256::digest(body.to_string().as_bytes());
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn new_run_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let now = chrono::Utc::now();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = u64::from(now.timestamp_subsec_nanos());
    let pid = u64::from(std::process::id());
    format!(
        "{}-{:06x}",
        now.format("%Y%m%d%H%M%S"),
        (nanos ^ (pid << 20) ^ n.wrapping_mul(0x9e37_79b9)) & 0xff_ffff
    )
}

const MAX_KEY_BYTES: usize = 256;

impl Service {
    /// Validates and stores a run. Nothing is stored when validation fails.
    pub fn submit(&self, request: Submit) -> Result<Submitted> {
        if request.idempotency_key.len() > MAX_KEY_BYTES {
            return Err(Error::Conflict(
                "the idempotency key is longer than 256 bytes".into(),
            ));
        }
        crate::validate::validate(&request.bundle).map_err(|errors| {
            Error::Conflict(format!("invalid workflow: {}", errors.join("; ")))
        })?;
        if request.bundle.document.kind != crate::spec::Kind::Workflow {
            return Err(Error::Conflict("only a Workflow can be submitted".into()));
        }
        let now = self.clock.now_ms();
        let id = new_run_id();
        let state = engine::init(&id, &request.bundle, &request.parameters, now)
            .map_err(Error::Conflict)?;
        self.store.submit(NewRun {
            id,
            workspace: self.workspace.clone(),
            idempotency_key: request.idempotency_key,
            request_digest: request_digest(&request.bundle, &request.parameters),
            bundle: request.bundle,
            state,
            now_ms: now,
        })
    }

    /// The run, if it belongs to this workspace.
    pub fn get(&self, id: &str) -> Result<Run> {
        let run = self.store.get(id)?;
        if run.workspace != self.workspace {
            return Err(Error::NotFound);
        }
        Ok(run)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<Run>> {
        self.store.list(&self.workspace, limit)
    }

    /// Applies a decision. Repeating an applied decision returns the run
    /// unchanged; a conflicting one is [`Error::Conflict`].
    pub fn decide(
        &self,
        id: &str,
        node: &str,
        decision: Decision,
        expected_revision: Option<i64>,
    ) -> Result<Run> {
        self.get(id)?;
        let now = self.clock.now_ms();
        let run =
            self.store
                .update(id, expected_revision, now, &mut |run| match engine::decide(
                    &mut run.state,
                    node,
                    decision,
                ) {
                    Ok(Decided::Applied) => Ok(true),
                    Ok(Decided::AlreadyApplied) => Ok(false),
                    Err(why) => Err(Error::Conflict(why)),
                })?;
        self.store
            .event(id, now, "decision", &format!("{node}: {decision:?}"))?;
        Ok(run)
    }

    /// Requests a stop. Stopping a stopped or stopping run is a no-op.
    pub fn stop(&self, id: &str, expected_revision: Option<i64>) -> Result<Run> {
        self.get(id)?;
        let now = self.clock.now_ms();
        self.store.update(id, expected_revision, now, &mut |run| {
            Ok(engine::stop(&mut run.state))
        })
    }
}

// SECTION: drive

/// How often a driving loop re-reads the run for decisions, stops and due
/// times made by other callers.
pub const POLL: Duration = Duration::from_millis(500);

struct Finished {
    node: String,
    attempt: u32,
    outcome: Outcome,
}

impl Service {
    /// Drives run `id` until it is final or `shutdown` fires. Takes the
    /// run's lease first; returns [`Error::Owned`] when another live
    /// process drives it. On shutdown, running attempts are canceled and
    /// their journal entries stay open, so the next owner applies the
    /// recovery rules instead of trusting a canceled outcome.
    pub async fn drive(
        &self,
        id: &str,
        executor: Arc<dyn Executor>,
        notifier: Arc<dyn Notifier>,
        shutdown: &CancellationToken,
    ) -> Result<Run> {
        self.get(id)?;
        self.store
            .claim(id, &self.owner, self.clock.now_ms(), LEASE_MS)?;
        let result = self.drive_owned(id, executor, notifier, shutdown).await;
        let _ = self.store.release(id, &self.owner);
        result
    }

    async fn drive_owned(
        &self,
        id: &str,
        executor: Arc<dyn Executor>,
        notifier: Arc<dyn Notifier>,
        shutdown: &CancellationToken,
    ) -> Result<Run> {
        let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel::<Finished>();
        let mut running: BTreeMap<String, (CancellationToken, tokio::task::JoinHandle<()>)> =
            BTreeMap::new();
        let mut last_heartbeat = self.clock.now_ms();
        self.recover(id, executor.as_ref())?;
        let mut run: Run;
        loop {
            // Advance and persist in one transaction, then act.
            let mut commands = Vec::new();
            let now = self.clock.now_ms();
            run = self.store.update(id, None, now, &mut |run| {
                let before = run.state.clone();
                commands = engine::advance(&mut run.state, &run.bundle, now);
                Ok(run.state != before)
            })?;
            for command in commands {
                match command {
                    Command::Start(attempt) => {
                        if running.contains_key(&attempt.node) {
                            continue;
                        }
                        let record = AttemptRecord {
                            run_id: id.to_string(),
                            safety: executor.safety(&attempt.work),
                            attempt: attempt.clone(),
                            outcome: None,
                            started_at_ms: now,
                        };
                        // Journal before the effect: recovery relies on it.
                        self.store.begin_attempt(&record)?;
                        self.store.event(
                            id,
                            now,
                            "attempt",
                            &format!(
                                "{} #{} ({})",
                                attempt.node, attempt.attempt, attempt.idempotency_key
                            ),
                        )?;
                        let token = shutdown.child_token();
                        let handle = spawn_attempt(
                            Arc::clone(&executor),
                            run.clone(),
                            attempt.clone(),
                            token.clone(),
                            done_tx.clone(),
                        );
                        running.insert(attempt.node.clone(), (token, handle));
                    }
                    Command::Gate { node, prompt } => {
                        self.store
                            .event(id, now, "gate", &format!("{node}: {prompt}"))?;
                        notifier.gate(&run, &node, &prompt);
                    }
                    Command::Cancel { node } => {
                        if let Some((token, _)) = running.get(&node) {
                            token.cancel();
                        }
                    }
                }
            }
            if run.state.phase.is_final() {
                notifier.finished(&run);
                return Ok(run);
            }
            // Wait for an attempt to end, the poll interval, or shutdown.
            tokio::select! {
                finished = done_rx.recv() => {
                    if let Some(finished) = finished {
                        running.remove(&finished.node);
                        self.record(id, finished)?;
                    }
                }
                () = tokio::time::sleep(POLL) => {}
                () = shutdown.cancelled() => {
                    for (token, _) in running.values() {
                        token.cancel();
                    }
                    for (_, (_, handle)) in std::mem::take(&mut running) {
                        let _ = handle.await;
                    }
                    return self.get(id);
                }
            }
            let now = self.clock.now_ms();
            if now - last_heartbeat >= HEARTBEAT.as_millis() as i64 {
                if let Err(error) = self.store.heartbeat(id, &self.owner, now, LEASE_MS) {
                    // The lease is gone: another process may now drive this
                    // run, so stop every attempt and leave its journal open.
                    for (token, _) in running.values() {
                        token.cancel();
                    }
                    for (_, (_, handle)) in std::mem::take(&mut running) {
                        let _ = handle.await;
                    }
                    return Err(error);
                }
                last_heartbeat = now;
            }
        }
    }

    /// Journals and applies one finished attempt, in that order: a crash
    /// between the two re-applies the journaled outcome on recovery.
    fn record(&self, id: &str, finished: Finished) -> Result<()> {
        let now = self.clock.now_ms();
        self.store
            .finish_attempt(id, &finished.node, finished.attempt, &finished.outcome)?;
        self.store.update(id, None, now, &mut |run| {
            Ok(engine::apply(
                &mut run.state,
                &run.bundle,
                &finished.node,
                finished.attempt,
                &finished.outcome,
                now,
            ) == engine::Applied::Recorded)
        })?;
        Ok(())
    }
}

fn spawn_attempt(
    executor: Arc<dyn Executor>,
    run: Run,
    attempt: Attempt,
    token: CancellationToken,
    done: tokio::sync::mpsc::UnboundedSender<Finished>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let work = executor.execute(&run, &attempt, &token);
        let outcome = match attempt.timeout_ms {
            Some(ms) => match tokio::time::timeout(Duration::from_millis(ms), work).await {
                Ok(outcome) => outcome,
                Err(_) => {
                    token.cancel();
                    Outcome::Errored {
                        message: format!("timed out after {ms} ms"),
                        transient: true,
                    }
                }
            },
            None => work.await,
        };
        // On shutdown the receiver is gone or ignored: the journal entry
        // stays open and recovery decides.
        let _ = done.send(Finished {
            node: attempt.node,
            attempt: attempt.attempt,
            outcome,
        });
    })
}

// SECTION: recovery

/// Whether an attempt with an unknown effect may run again automatically.
pub fn replayable(safety: RetrySafety) -> bool {
    matches!(
        safety,
        RetrySafety::ReadOnly | RetrySafety::Idempotent | RetrySafety::IdempotentWithKey
    )
}

impl Service {
    /// Reconciles a run a previous owner left behind: applies journaled
    /// outcomes, replays replay-safe attempts with their original key, and
    /// records every other in-flight attempt as interrupted, which pauses
    /// the run for a decision. Idempotent: a second call changes nothing.
    pub fn recover(&self, id: &str, executor: &dyn Executor) -> Result<Run> {
        let open: BTreeMap<(String, u32), AttemptRecord> = self
            .store
            .open_attempts(id)?
            .into_iter()
            .map(|r| ((r.attempt.node.clone(), r.attempt.attempt), r))
            .collect();
        let run = self.get(id)?;
        let now = self.clock.now_ms();
        let mut replays = Vec::new();
        let mut interrupted = Vec::new();
        for node in run.state.nodes.values() {
            if node.phase != engine::NodePhase::Running {
                continue;
            }
            match open.get(&(node.id.clone(), node.attempts)) {
                // Never journaled: the effect never started.
                None => replays.push(node.id.clone()),
                Some(record) => {
                    let safety = record
                        .safety
                        .min_safety(executor.safety(&record.attempt.work));
                    if replayable(safety) {
                        replays.push(node.id.clone());
                    } else {
                        interrupted.push((node.id.clone(), node.attempts));
                    }
                }
            }
        }
        // Finished journal entries whose outcome never reached the state.
        let mut journaled = Vec::new();
        for node in run.state.nodes.values() {
            if node.phase == engine::NodePhase::Running
                && !open.contains_key(&(node.id.clone(), node.attempts))
                && let Some(outcome) = self.store.finished_outcome(id, &node.id, node.attempts)?
            {
                journaled.push((node.id.clone(), node.attempts, outcome));
            }
        }
        let run = self.store.update(id, None, now, &mut |run| {
            let mut changed = false;
            for (node, attempt, outcome) in &journaled {
                changed |= engine::apply(&mut run.state, &run.bundle, node, *attempt, outcome, now)
                    == engine::Applied::Recorded;
            }
            for (node, attempt) in &interrupted {
                let outcome = Outcome::Interrupted {
                    message: "Otto stopped while this step ran; its effect is unknown and it is \
                              not safe to repeat automatically. Retry, skip or fail it."
                        .into(),
                };
                changed |=
                    engine::apply(&mut run.state, &run.bundle, node, *attempt, &outcome, now)
                        == engine::Applied::Recorded;
            }
            for node in &replays {
                if journaled.iter().any(|(n, ..)| n == node) {
                    continue;
                }
                // Back to the same attempt: advance starts it again with
                // the same number, so the same idempotency key.
                if let Some(entry) = run.state.nodes.get_mut(node) {
                    entry.phase = engine::NodePhase::Retrying;
                    entry.attempts = entry.attempts.saturating_sub(1);
                    entry.due_at_ms = None;
                    changed = true;
                }
            }
            Ok(changed)
        })?;
        for (node, attempt) in &interrupted {
            let outcome = Outcome::Interrupted {
                message: "recovered after a crash".into(),
            };
            self.store.finish_attempt(id, node, *attempt, &outcome)?;
            self.store
                .event(id, now, "interrupted", &format!("{node} #{attempt}"))?;
        }
        for node in &replays {
            self.store.event(id, now, "replay", node)?;
        }
        Ok(run)
    }
}

/// The weaker of two retry safeties: a journaled declaration can only be
/// narrowed by the current executor, never widened.
trait MinSafety {
    fn min_safety(self, other: RetrySafety) -> RetrySafety;
}

impl MinSafety for RetrySafety {
    fn min_safety(self, other: RetrySafety) -> RetrySafety {
        fn rank(safety: RetrySafety) -> u8 {
            match safety {
                RetrySafety::ReadOnly => 3,
                RetrySafety::Idempotent => 2,
                RetrySafety::IdempotentWithKey => 1,
                RetrySafety::NonIdempotent => 0,
            }
        }
        if rank(self) <= rank(other) {
            self
        } else {
            other
        }
    }
}

#[cfg(test)]
mod tests;
