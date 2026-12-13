//! Process-wide view of live session writer authority for signal handling.

use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::SessionHandle;

#[derive(Default)]
pub struct WriterRegistry {
    sessions: Mutex<Vec<Weak<dyn SessionHandle>>>,
}

impl WriterRegistry {
    pub fn register(&self, session: &Arc<dyn SessionHandle>) {
        let mut registered = self.sessions.lock().expect("writer registry mutex");
        registered.retain(|session| session.strong_count() > 0);
        registered.push(Arc::downgrade(session));
    }

    /// The number of registered sessions that are still alive or not yet
    /// pruned, for tests of the pruning on `register`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn registered_for_test(&self) -> usize {
        self.sessions.lock().expect("writer registry mutex").len()
    }

    pub fn holds_writer(&self) -> bool {
        let sessions = {
            let mut registered = self.sessions.lock().expect("writer registry mutex");
            registered.retain(|session| session.strong_count() > 0);
            registered
                .iter()
                .filter_map(Weak::upgrade)
                .collect::<Vec<_>>()
        };
        sessions
            .iter()
            .filter_map(|session| session.lease())
            .any(|ownership| ownership.check().is_ok())
    }
}

fn global() -> &'static WriterRegistry {
    static REGISTRY: OnceLock<WriterRegistry> = OnceLock::new();
    REGISTRY.get_or_init(WriterRegistry::default)
}

pub fn register_writer_session(session: &Arc<dyn SessionHandle>) {
    global().register(session);
}

pub fn holds_writer_ownership() -> bool {
    global().holds_writer()
}
