//! Process-owned scheduling for native session-family expiry.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use otto_platform::log::Logger;
use tokio::task::JoinHandle;
use tokio_util::sync::{CancellationToken, DropGuard};

const CADENCE: Duration = Duration::from_secs(60);

/// One worker per installed frontend, not per workspace or session.
#[must_use]
pub(crate) struct SessionRetention {
    cancel: DropGuard,
    task: JoinHandle<()>,
}

impl SessionRetention {
    pub(crate) async fn start(
        root: &Path,
        logger: &Arc<Logger>,
        no_session: bool,
        parent: &CancellationToken,
    ) -> Option<Self> {
        if no_session || parent.is_cancelled() {
            return None;
        }
        let root = root.to_owned();
        let logger = Arc::clone(logger);
        Some(
            Self::start_worker(parent, move |cancel| {
                scan_root(root.clone(), Arc::clone(&logger), cancel)
            })
            .await,
        )
    }

    async fn start_worker<F, Fut>(parent: &CancellationToken, scan: F) -> Self
    where
        F: Fn(CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let cancel = parent.child_token();
        let guard = cancel.clone().drop_guard();
        scan(cancel.clone()).await;
        let task = tokio::spawn(run_periodically(cancel, scan));
        Self {
            cancel: guard,
            task,
        }
    }

    pub(crate) async fn stop(self) {
        // Also cancel when the owner is dropped without an explicit stop.
        drop(self.cancel);
        let _ = self.task.await;
    }
}

async fn run_periodically<F, Fut>(cancel: CancellationToken, scan: F)
where
    F: Fn(CancellationToken) -> Fut,
    Fut: Future<Output = ()>,
{
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(CADENCE) => {}
        }
        // Wait for the pass before arming the timer again. Slow I/O cannot
        // queue a burst of catch-up scans, and shutdown waits for this pass.
        scan(cancel.clone()).await;
    }
}

async fn scan_root(root: PathBuf, logger: Arc<Logger>, cancel: CancellationToken) {
    if cancel.is_cancelled() {
        return;
    }
    let scan_logger = Arc::clone(&logger);
    let result = tokio::task::spawn_blocking(move || {
        // The resolved root is shared by every workspace of an installed
        // server. Also coalesce overlapping passes from in-process runners.
        let Some(pass) = RootPass::try_begin(root) else {
            return;
        };
        if cancel.is_cancelled() {
            return;
        }
        match otto_session::expire_session_families(&pass.0, SystemTime::now()) {
            Ok(report) if report.failed > 0 => scan_logger.warn(
                "session retention pass incomplete",
                &[("failed", report.failed.to_string())],
            ),
            Ok(_) => {}
            Err(_) => scan_logger.warn("session retention scan failed", &[]),
        }
    })
    .await;
    if result.is_err() {
        logger.warn("session retention worker failed", &[]);
    }
}

static SCANNING: std::sync::LazyLock<Mutex<HashSet<PathBuf>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashSet::new()));

struct RootPass(PathBuf);

impl RootPass {
    fn try_begin(root: PathBuf) -> Option<Self> {
        SCANNING.lock().ok()?.insert(root.clone()).then_some(())?;
        Some(Self(root))
    }
}

impl Drop for RootPass {
    fn drop(&mut self) {
        if let Ok(mut scanning) = SCANNING.lock() {
            scanning.remove(&self.0);
        }
    }
}

#[cfg(test)]
mod tests;
