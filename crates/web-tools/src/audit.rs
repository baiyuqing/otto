//! Public-web decisions only. The sink never receives request or response data.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const POLICY_REVISION: &str = "public-web-v1";
type Sink = dyn Fn(&[(&str, String)]) + Send + Sync;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
tokio::task_local! {
    static CORRELATION_ID: u64;
}

#[derive(Clone, Default)]
pub(crate) struct Audit(Option<Arc<Sink>>);

impl Audit {
    pub(crate) fn new(sink: impl Fn(&[(&str, String)]) + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(sink)))
    }

    pub(crate) async fn scope<T>(&self, work: impl Future<Output = T>) -> T {
        if self.0.is_some() {
            CORRELATION_ID.scope(next_id(), work).await
        } else {
            work.await
        }
    }

    /// Both arguments must be fixed policy codes, never derived from the request.
    pub(crate) fn record(&self, decision: &'static str, reason: &'static str) {
        if let Some(sink) = &self.0 {
            let id = CORRELATION_ID
                .try_with(|id| *id)
                .unwrap_or_else(|_| next_id());
            sink(&[
                ("operation_class", "public_web".into()),
                ("policy_revision", POLICY_REVISION.into()),
                ("decision", decision.into()),
                ("reason", reason.into()),
                ("correlation_id", format!("{id:016x}")),
            ]);
        }
    }
}

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}
