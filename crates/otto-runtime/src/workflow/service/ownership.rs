//! Workspace ownership follows effects, not the lifetime of a local session.
use super::*;

type Acquire = Box<dyn Fn() -> Result<Box<dyn Send>, String> + Send + Sync>;

#[derive(Default)]
pub(super) struct Ownership {
    acquire: Option<Acquire>,
    lease: Option<Box<dyn Send>>,
    pub(super) operations: usize,
    pinned: bool,
    closed: bool,
}

pub(super) struct Operation<'a>(pub(super) &'a Controller);

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        let mut ownership = self.0.guard.lock().unwrap_or_else(|p| p.into_inner());
        ownership.operations -= 1;
        self.0.release_idle(&mut ownership);
    }
}

impl Controller {
    #[cfg(test)]
    pub(crate) fn set_guard(&self, guard: Box<dyn Send>) {
        let mut ownership = self.guard.lock().unwrap_or_else(|p| p.into_inner());
        ownership.lease = Some(guard);
        ownership.pinned = true;
    }

    pub(crate) fn set_ownership(
        &self,
        lease: Box<dyn Send>,
        acquire: impl Fn() -> Result<Box<dyn Send>, String> + Send + Sync + 'static,
    ) {
        let mut ownership = self.guard.lock().unwrap_or_else(|p| p.into_inner());
        ownership.acquire = Some(Box::new(acquire));
        ownership.lease = Some(lease);
        self.release_idle(&mut ownership);
    }

    /// Explicit runtime owners (not ordinary local session composition) reserve
    /// the workspace even when no run is active.
    pub(crate) fn reserve(&self) -> Result<(), Error> {
        let _operation = self.operation()?;
        self.guard.lock().map_err(|_| runtime_unavailable())?.pinned = true;
        Ok(())
    }

    pub(super) fn operation(&self) -> Result<Operation<'_>, Error> {
        let mut ownership = self.guard.lock().map_err(|_| runtime_unavailable())?;
        if ownership.closed {
            return Err(Error::unavailable("workflow runtime is closed"));
        }
        let acquired = ownership.lease.is_none() && ownership.acquire.is_some();
        if acquired {
            let acquire = ownership
                .acquire
                .as_ref()
                .expect("checked acquisition source");
            ownership.lease = Some(acquire().map_err(Error::unavailable)?);
            // A formerly idle controller cannot trust its old in-memory view:
            // another owner may have run, or crashed, since its last effect.
            if let Err(error) = self.store.recover(&self.workspace) {
                ownership.lease.take();
                return Err(error);
            }
        }
        ownership.operations += 1;
        drop(ownership);
        let operation = Operation(self);
        if acquired && let Some(service) = self.attached_approvals()? {
            self.reconcile_approvals(&service)
                .map_err(Error::unavailable)?;
        }
        Ok(operation)
    }

    fn release_idle(&self, ownership: &mut Ownership) {
        if ownership.pinned || ownership.operations != 0 || ownership.acquire.is_none() {
            return;
        }
        // A human gate is live ownership even though its driver has returned.
        // Fail closed if durable state cannot establish that release is safe.
        let idle = self.list().and_then(|runs| {
            for run in runs.into_iter().filter(|run| !run.status.is_final()) {
                if matches!(run.status, RunStatus::Running | RunStatus::Canceling) {
                    return Ok(false);
                }
                if self
                    .requests(&run.id)?
                    .iter()
                    .any(|request| request.status == "pending")
                {
                    return Ok(false);
                }
            }
            Ok(true)
        });
        if ownership.closed || matches!(idle, Ok(true)) {
            ownership.lease.take();
        }
    }

    pub(super) fn finish_close(&self) {
        let mut ownership = self.guard.lock().unwrap_or_else(|p| p.into_inner());
        ownership.closed = true;
        if !ownership.pinned && ownership.operations == 0 {
            ownership.lease.take();
        }
    }
}
