//! The loop that drives a run through its steps.

use super::*;

impl Controller {
    pub(super) async fn drive(
        &self,
        run_id: &str,
        cancel: &CancellationToken,
    ) -> Result<(), Error> {
        loop {
            if cancel.is_cancelled() {
                return Ok(());
            }
            let run = self.get(run_id)?;
            if run.status != RunStatus::Running {
                return Ok(());
            }
            let ready: Vec<StepRecord> = run
                .steps
                .iter()
                .filter(|step| step.status == StepStatus::Ready)
                .cloned()
                .collect();
            if ready.is_empty() {
                return Ok(());
            }

            let mut agents = Vec::new();
            for step in ready {
                match step.kind {
                    StepKind::Approval => {
                        let request_id = random_id()
                            .map_err(|_| Error::internal("generate workflow id failed"))?;
                        let request = self.store.request_approval(&request_id, run_id, &step.id)?;
                        if let Some(service) = self.attached_approvals()? {
                            crate::workflow::approval::publish(&service, &self.workspace, &request)
                                .map_err(approval_failure)?;
                        }
                    }
                    StepKind::Agent | StepKind::Handoff => agents.push(step),
                }
            }
            if agents.is_empty() {
                continue;
            }

            let budget = self.run_budget(run_id);
            let mut attempts = JoinSet::new();
            // Canceled by the first attempt of this batch whose deadline
            // expires. Its interruption pauses the run, so a step still
            // waiting for a permit at that point is not claimed and stays
            // ready for an explicit retry.
            let deadline_expired = CancellationToken::new();
            for step in agents {
                let permit = tokio::select! {
                    biased;
                    () = cancel.cancelled() => {
                        self.drain_batch(&run, cancel, attempts).await;
                        return Ok(());
                    }
                    permit = Arc::clone(&self.semaphore).acquire_owned() => {
                        match permit {
                            Ok(permit) => permit,
                            Err(_) => {
                                self.drain_batch(&run, cancel, attempts).await;
                                return Err(runtime_unavailable());
                            }
                        }
                    }
                };
                if cancel.is_cancelled() {
                    drop(permit);
                    self.drain_batch(&run, cancel, attempts).await;
                    return Ok(());
                }
                if deadline_expired.is_cancelled() {
                    drop(permit);
                    break;
                }
                let attempt = match self.claim_attempt(&run, &step, run_id, &budget) {
                    Ok(attempt) => attempt,
                    Err(error) => {
                        drop(permit);
                        self.drain_batch(&run, cancel, attempts).await;
                        return Err(error);
                    }
                };
                let executor = Arc::clone(&self.executor);
                let parent_cancel = cancel.clone();
                let started = Instant::now();
                let deadlines = self.deadlines;
                let deadline_expired = deadline_expired.clone();
                attempts.spawn(async move {
                    let deadline = deadlines
                        .step_timeout
                        .map_or_else(Deadline::unlimited, Deadline::after);
                    let control = Control::new(deadline);
                    let execute = crate::subagent::provenance::non_parent(executor.execute(attempt.clone(), &control));
                    tokio::pin!(execute);
                    let mut timed_out = false;
                    let result = tokio::select! {
                        biased;
                        result = &mut execute => result,
                        () = parent_cancel.cancelled() => {
                            control.stop(otto_core::model::OperationStopReason::UserCancellation);
                            execute.await
                        }
                        () = deadline.expired() => {
                            timed_out = true;
                            deadline_expired.cancel();
                            control.stop(otto_core::model::OperationStopReason::Deadline);
                            // Grace is only an observation window. Keep owning
                            // the effectful future until it safely settles.
                            match tokio::time::timeout(deadlines.cancellation_grace, &mut execute).await {
                                Ok(result) => result,
                                Err(_) => execute.await,
                            }
                        }
                    };
                    drop(permit);
                    (
                        attempt,
                        result,
                        parent_cancel.is_cancelled(),
                        timed_out,
                        started,
                    )
                });
            }

            let mut outcome = BatchOutcome::default();
            while let Some(joined) = attempts.join_next().await {
                if let Err(error) = self.settle_attempt(&run, cancel, joined, &mut outcome) {
                    self.drain_batch(&run, cancel, attempts).await;
                    return Err(error);
                }
            }
            let BatchOutcome { failed, timed_out } = outcome;
            // A batch canceled by a rejection, `cancel` or `close` belongs to
            // that caller: the driver leaves the run status to it. A batch
            // whose own failure canceled its attempts must still settle below.
            if cancel.is_cancelled() && !failed && !timed_out {
                return Ok(());
            }
            // Each settled attempt settles the run in its own transaction; settle
            // once more so a batch that ended in failure or timeout can never leave
            // the run `running` with no owner.
            let transition = self.store.settle(run_id)?;
            if transition.ended() && transition.after == RunStatus::Failed {
                self.retire_stale_gates(run_id);
            }
            self.log_if_ended(run_id, transition);
            if timed_out || failed {
                return Ok(());
            }
        }
    }

    /// Claims the step in the store and builds its attempt. The prompt is
    /// assembled first, so a prompt that cannot be built claims nothing.
    fn claim_attempt(
        &self,
        run: &Run,
        step: &StepRecord,
        run_id: &str,
        budget: &otto_core::agent::budget::RootBudget,
    ) -> Result<Attempt, Error> {
        let agent_definition = run
            .definition
            .agents
            .iter()
            .find(|definition| definition.name == step.agent)
            .cloned()
            .ok_or_else(|| Error::internal("workflow agent snapshot is missing"))?;
        let prompt = attempt_prompt(run, step)?;
        let next_attempt = step.attempt.saturating_add(1);
        let run_root = self.transcript_root.join(run_id);
        let step_root = run_root.join(&step.id);
        let attempt_root = step_root.join(next_attempt.to_string());
        for directory in [&self.transcript_root, &run_root, &step_root, &attempt_root] {
            secure_directory(directory)?;
        }
        let session_id =
            random_id().map_err(|_| Error::internal("generate workflow session id failed"))?;
        let workspace_key = otto_session::workspace_key(Path::new(&run.workspace))
            .map_err(|_| Error::unavailable("resolve workflow transcript path failed"))?;
        let transcript_path = attempt_root
            .join(workspace_key)
            .join(format!("{session_id}{}", self.executor.transcript_suffix()))
            .to_string_lossy()
            .into_owned();
        let attempt_number = self.store.claim_ready(run_id, &step.id, &transcript_path)?;
        Ok(Attempt {
            run_id: run_id.to_string(),
            step_id: step.id.clone(),
            agent: step.agent.clone(),
            agent_definition,
            prompt,
            attempt: attempt_number,
            session_id,
            transcript_root: attempt_root.to_string_lossy().into_owned(),
            transcript_path,
            budget: budget.clone(),
        })
    }

    /// Records one settled attempt of the batch. An attempt that ended after
    /// the run's cancellation is recorded as canceled whatever it returned;
    /// in a canceling run the last such record makes the run `canceled`.
    fn settle_attempt(
        &self,
        run: &Run,
        cancel: &CancellationToken,
        joined: Result<AttemptEnd, tokio::task::JoinError>,
        outcome: &mut BatchOutcome,
    ) -> Result<(), Error> {
        let (attempt, result, canceled, attempt_timed_out, started) =
            joined.map_err(|_| Error::internal("workflow attempt task failed"))?;
        let (run_id, step_id, number) = (&attempt.run_id, &attempt.step_id, attempt.attempt);
        let (transition, status) = if attempt_timed_out {
            outcome.timed_out = true;
            let error = "workflow step deadline exceeded";
            let transition = self
                .store
                .interrupt_attempt(run_id, step_id, number, error)?;
            (transition, "interrupted")
        } else if canceled {
            (
                self.store.cancel_attempt(run_id, step_id, number)?,
                "canceled",
            )
        } else {
            match result {
                Ok(result) => {
                    let transition =
                        self.store
                            .finish_attempt(run_id, step_id, number, Ok(&result))?;
                    (transition, "succeeded")
                }
                Err(error) => {
                    let transition =
                        self.store
                            .finish_attempt(run_id, step_id, number, Err(&error))?;
                    // The failure canceled the run's waiting gates.
                    self.retire_stale_gates(run_id);
                    cancel.cancel();
                    outcome.failed = true;
                    (transition, "failed")
                }
            }
        };
        self.log_step_finished(run, step_id, status, started);
        self.log_if_ended(run_id, transition);
        Ok(())
    }

    /// Leaves the batch loop with attempts still in `attempts`: cancels them
    /// through the run's cancellation path and waits for each to settle, so
    /// the executors' cleanup finishes before the driver returns. Store errors
    /// while recording are dropped; the caller reports its own error and the
    /// pause that follows interrupts any attempt left running.
    async fn drain_batch(
        &self,
        run: &Run,
        cancel: &CancellationToken,
        mut attempts: JoinSet<AttemptEnd>,
    ) {
        cancel.cancel();
        let mut outcome = BatchOutcome::default();
        while let Some(joined) = attempts.join_next().await {
            let _ = self.settle_attempt(run, cancel, joined, &mut outcome);
        }
    }
}

type AttemptEnd = (Attempt, Result<String, String>, bool, bool, Instant);

#[derive(Default)]
struct BatchOutcome {
    failed: bool,
    timed_out: bool,
}
