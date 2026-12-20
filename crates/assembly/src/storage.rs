//! The composition boundary for local storage. Services receive domain ports.
use std::path::Path;
use std::sync::Arc;

use otto_approval::repository::ApprovalStore;
use otto_schedule::ScheduleStore;
use otto_session::SessionRepository;
use otto_storage::{Connection, OpenOptions, OpenPolicy, SqlDriver};
use otto_subagent::record::TaskRepository;
use otto_usage::repository::UsageRepository;

/// Opens the current repository schemas through one `SqlDriver`.
pub struct SqlRepositories {
    driver: Arc<dyn SqlDriver>,
}

impl SqlRepositories {
    pub fn new(driver: Arc<dyn SqlDriver>) -> Self {
        Self { driver }
    }

    /// Opens the database at `path`, creating it when missing.
    fn connection(&self, path: &Path) -> otto_storage::Result<Connection> {
        Connection::open_with_driver(
            self.driver.as_ref(),
            path,
            OpenOptions {
                read_only: false,
                policy: OpenPolicy::CreateIfMissing,
            },
        )
    }

    pub fn approvals(&self, path: &Path) -> otto_approval::Result<Arc<dyn ApprovalStore>> {
        let connection = self
            .connection(path)
            .map_err(|_| otto_approval::Error::Unavailable)?;
        Ok(Arc::new(otto_approval::sqlite::Store::from_connection(
            connection,
        )?))
    }
    pub fn schedule(&self, path: &Path) -> otto_schedule::Result<Arc<dyn ScheduleStore>> {
        let connection = self.connection(path).map_err(|_| otto_schedule::Error)?;
        Ok(Arc::new(
            otto_schedule::sqlite::SqliteScheduleStore::from_connection(connection)?,
        ))
    }
    pub fn workflow(
        &self,
        path: &Path,
    ) -> otto_workflow::store::Result<Arc<dyn otto_workflow::store::Store>> {
        let connection = self
            .connection(path)
            .map_err(|error| otto_workflow::store::Error::Storage(error.to_string()))?;
        Ok(Arc::new(
            otto_workflow::sqlite::SqliteStore::from_connection(connection)?,
        ))
    }
    pub fn usage(&self, path: &Path) -> otto_usage::Result<Arc<dyn UsageRepository>> {
        let connection = self.connection(path).map_err(|_| otto_usage::Error)?;
        Ok(Arc::new(otto_usage::Store::from_connection(connection)?))
    }
    pub fn tasks(&self, path: &Path) -> otto_subagent::record::Result<Arc<dyn TaskRepository>> {
        let connection = self
            .connection(path)
            .map_err(|_| otto_subagent::record::Error)?;
        Ok(Arc::new(otto_subagent::sqlite::Store::from_connection(
            connection,
        )?))
    }
}

/// Domain repositories at their local paths plus the POSIX session repository.
pub struct Storage {
    repositories: SqlRepositories,
    sessions: Arc<dyn SessionRepository>,
}

impl Default for Storage {
    fn default() -> Self {
        Self {
            repositories: SqlRepositories::new(Arc::new(
                otto_storage::drivers::sqlite::SqliteDriver,
            )),
            sessions: Arc::new(otto_session::PosixSessionRepository::new(
                Arc::new(otto_fs::PosixDriver),
                otto_session::lease::new_keeper(),
            )),
        }
    }
}

impl Storage {
    /// The default domain repositories with `sessions` in place of the POSIX
    /// session repository, such as the passphrase-encrypted one.
    pub fn with_sessions(sessions: Arc<dyn SessionRepository>) -> Self {
        Self {
            sessions,
            ..Self::default()
        }
    }

    pub fn sessions(&self) -> &dyn SessionRepository {
        self.sessions.as_ref()
    }

    /// The session repository, for a component that keeps it.
    pub fn shared_sessions(&self) -> Arc<dyn SessionRepository> {
        Arc::clone(&self.sessions)
    }

    pub fn approvals(&self, path: &Path) -> otto_approval::Result<Arc<dyn ApprovalStore>> {
        self.repositories.approvals(path)
    }
    pub fn schedule(&self, path: &Path) -> otto_schedule::Result<Arc<dyn ScheduleStore>> {
        self.repositories.schedule(path)
    }
    pub fn workflow(
        &self,
        path: &Path,
    ) -> otto_workflow::store::Result<Arc<dyn otto_workflow::store::Store>> {
        self.repositories.workflow(path)
    }
    pub fn usage(&self, path: &Path) -> otto_usage::Result<Arc<dyn UsageRepository>> {
        self.repositories.usage(path)
    }
    pub fn tasks(&self, path: &Path) -> otto_subagent::record::Result<Arc<dyn TaskRepository>> {
        self.repositories.tasks(path)
    }
}

#[cfg(test)]
mod sessions_tests;
#[cfg(test)]
mod tests;
