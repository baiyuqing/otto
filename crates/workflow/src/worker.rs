//! The background worker: finds this workspace's runs that no live process
//! drives (new submits, and runs whose owner died) and drives each of them
//! until it is final, paused for a decision, or the process shuts down.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::driver::{Executor, Notifier, Service};
use crate::store::Error;

/// How often the worker looks for runs without an owner.
pub const SCAN: Duration = Duration::from_secs(2);

pub struct Worker {
    pub service: Arc<Service>,
    pub executor: Arc<dyn Executor>,
    pub notifier: Arc<dyn Notifier>,
    /// Rung by the tools and the API after a change, to scan at once.
    pub wake: Arc<Notify>,
}

impl Worker {
    /// Runs until `shutdown` fires, then waits for every driven run to
    /// release its lease.
    pub async fn run(self, shutdown: CancellationToken) {
        let mut driving: BTreeMap<String, tokio::task::JoinHandle<()>> = BTreeMap::new();
        loop {
            driving.retain(|_, handle| !handle.is_finished());
            let now = self.service.clock.now_ms();
            if let Ok(ids) = self.service.store.orphaned(&self.service.workspace, now) {
                for id in ids {
                    if driving.contains_key(&id) {
                        continue;
                    }
                    let handle = self.spawn(id.clone(), shutdown.child_token());
                    driving.insert(id, handle);
                }
            }
            tokio::select! {
                () = shutdown.cancelled() => break,
                () = self.wake.notified() => {}
                () = tokio::time::sleep(SCAN) => {}
            }
        }
        for (_, handle) in driving {
            let _ = handle.await;
        }
    }

    fn spawn(&self, id: String, shutdown: CancellationToken) -> tokio::task::JoinHandle<()> {
        let service = Arc::clone(&self.service);
        let executor = Arc::clone(&self.executor);
        let notifier = Arc::clone(&self.notifier);
        tokio::spawn(async move {
            match service.drive(&id, executor, notifier, &shutdown).await {
                // Another process took it first, or it ended meanwhile.
                Ok(_) | Err(Error::Owned) | Err(Error::Conflict(_)) | Err(Error::NotFound) => {}
                Err(Error::Storage(error)) => {
                    let _ =
                        service
                            .store
                            .event(&id, service.clock.now_ms(), "driver_error", &error);
                }
            }
        })
    }
}

#[cfg(test)]
mod tests;
