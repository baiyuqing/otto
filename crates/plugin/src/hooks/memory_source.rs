//! A trusted package's `memory` command exposed as an `otto_core::memory::MemoryService`.
//! Each operation runs the command once: one JSON request on stdin, one JSON reply on stdout.
use super::{CommandError, Package, Runtime, memory_storage};
use otto_config::plugins::MemoryCommand;
use otto_core::{
    memory::{
        Error, ErrorKind, ForgetRequest, InspectRequest, InspectResult, LifecycleRequest,
        LifecycleResult, MemoryService, ObserveRequest, Operation, RecallRequest, RecallResult,
        Receipt, RememberRequest, Result, ServiceDescription,
    },
    operation::OperationControl,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// The reply of the memory command: exactly one of `result` or `error`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Result(Value),
    Error(ReplyError),
}
/// Only the kind is read; any other plugin text is rejected, not stored.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyError {
    kind: ErrorKind,
}

/// Operations whose effect may have happened when the command is interrupted.
fn is_effectful(operation: &str) -> bool {
    matches!(operation, "observe" | "remember" | "forget")
}

impl Runtime {
    /// Starts the memory service of package `package_name` and reads its description.
    pub async fn memory_source(
        self: &Arc<Self>,
        snapshot: &crate::Snapshot,
        package_name: &str,
        control: &dyn OperationControl,
    ) -> std::result::Result<PluginMemoryService, String> {
        let Some(installed) = snapshot.packages.iter().find(|p| p.name == package_name) else {
            return Err(format!(
                "memory plugin \"{package_name}\" is not installed or is disabled"
            ));
        };
        if !installed.trusted {
            return Err(format!(
                "memory plugin \"{package_name}\" is not trusted; run otto plugin trust {package_name}"
            ));
        }
        let Some(memory_command) = installed.package.otto.memory.clone() else {
            return Err(format!(
                "memory plugin \"{package_name}\" declares no memory component"
            ));
        };
        let Some(package) = self
            .packages
            .iter()
            .find(|p| p.installed.name == package_name)
        else {
            return Err(format!(
                "memory plugin \"{package_name}\" is not installed or is disabled"
            ));
        };
        // The one directory outside the workspace that the memory command may
        // write. The path is fixed here, so no configuration, manifest or model
        // argument selects it.
        let memory_directory =
            memory_storage::user_memory_directory(&self.home).map_err(|failure| match failure {
                memory_storage::Failure::Refused => format!(
                    "memory plugin \"{package_name}\" cannot start: ~/.otto or ~/.otto/memory is a symbolic link or not a directory"
                ),
                memory_storage::Failure::Io => format!(
                    "memory plugin \"{package_name}\" cannot start: cannot create ~/.otto/memory"
                ),
            })?;
        let description = run_command::<ServiceDescription>(
            self,
            package,
            &memory_command,
            &memory_directory,
            "describe",
            None,
            control,
        )
        .await
        .map_err(|error| {
            format!(
                "memory plugin \"{package_name}\" describe failed: {}",
                error.detail
            )
        })?;
        Ok(PluginMemoryService {
            runtime: self.clone(),
            package: package.clone(),
            memory_command,
            memory_directory,
            description,
        })
    }
}

/// Runs the memory command for `operation` and maps every failure to a safe `Error`.
async fn run_command<Res: DeserializeOwned>(
    runtime: &Runtime,
    package: &Package,
    memory_command: &MemoryCommand,
    memory_directory: &Path,
    operation: &str,
    request: Option<Value>,
    control: &dyn OperationControl,
) -> Result<Res> {
    let mut input = json!({"version": 1, "operation": operation});
    if let Some(request) = request {
        input["request"] = request;
    }
    let output = runtime
        .command_scoped(
            super::Handler {
                command: &memory_command.command,
                timeout: &memory_command.timeout,
            },
            Some(package),
            input,
            control,
            None,
            otto_sandbox::WriteScope::WorkspaceAnd(memory_directory.to_path_buf()),
        )
        .await
        .map_err(|error: CommandError| {
            use otto_core::memory::ErrorDiagnostic;
            let mut mapped = Error::new(if error.stop.is_some() && is_effectful(operation) {
                ErrorKind::OutcomeUnknown
            } else {
                ErrorKind::Unavailable
            });
            mapped.diagnostic = match error.stop {
                Some(super::CommandStop::Deadline) => Some(ErrorDiagnostic::Timeout),
                Some(super::CommandStop::Cancelled) => Some(ErrorDiagnostic::Cancelled),
                _ => None,
            };
            mapped
        })?;
    match serde_json::from_str::<Reply>(&runtime.redact_json(&output)) {
        Ok(Reply::Result(value)) => {
            serde_json::from_value(value).map_err(|_| Error::new(ErrorKind::Unavailable))
        }
        Ok(Reply::Error(error)) => Err(Error::new(error.kind)),
        Err(_) => Err(Error::new(ErrorKind::Unavailable)),
    }
}

pub struct PluginMemoryService {
    runtime: Arc<Runtime>,
    package: Package,
    memory_command: MemoryCommand,
    /// Physical path of `~/.otto/memory`, the memory command's extra writable directory.
    memory_directory: PathBuf,
    description: ServiceDescription,
}

impl PluginMemoryService {
    async fn call<Req: Serialize, Res: DeserializeOwned>(
        &self,
        operation: Operation,
        request: &Req,
        control: &dyn OperationControl,
    ) -> Result<Res> {
        let name = serde_json::to_value(operation)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput))?;
        let request =
            serde_json::to_value(request).map_err(|_| Error::new(ErrorKind::InvalidInput))?;
        run_command(
            &self.runtime,
            &self.package,
            &self.memory_command,
            &self.memory_directory,
            &name,
            Some(request),
            control,
        )
        .await
    }
}

#[async_trait::async_trait]
impl MemoryService for PluginMemoryService {
    fn describe(&self) -> ServiceDescription {
        self.description.clone()
    }
    async fn recall(
        &self,
        request: &RecallRequest,
        control: &dyn OperationControl,
    ) -> Result<RecallResult> {
        self.call(Operation::Recall, request, control).await
    }
    async fn observe(
        &self,
        request: &ObserveRequest,
        control: &dyn OperationControl,
    ) -> Result<Receipt> {
        self.call(Operation::Observe, request, control).await
    }
    async fn remember(
        &self,
        request: &RememberRequest,
        control: &dyn OperationControl,
    ) -> Result<Receipt> {
        // The sandbox keeps `<workspace>/.otto` read-only, so the host creates
        // `.otto/memory` before the plugin writes a workspace memory. No other
        // operation creates it.
        if request
            .context
            .write_scope
            .as_ref()
            .is_some_and(|scope| scope.namespace == "workspace")
        {
            memory_storage::ensure_workspace_memory(&self.runtime.execution.workspace).map_err(
                |failure| {
                    Error::new(match failure {
                        memory_storage::Failure::Refused => ErrorKind::Rejected,
                        memory_storage::Failure::Io => ErrorKind::Unavailable,
                    })
                },
            )?;
        }
        self.call(Operation::Remember, request, control).await
    }
    async fn forget(
        &self,
        request: &ForgetRequest,
        control: &dyn OperationControl,
    ) -> Result<Receipt> {
        self.call(Operation::Forget, request, control).await
    }
    async fn inspect(
        &self,
        request: &InspectRequest,
        control: &dyn OperationControl,
    ) -> Result<InspectResult> {
        self.call(Operation::Inspect, request, control).await
    }
    async fn lifecycle(
        &self,
        request: &LifecycleRequest,
        control: &dyn OperationControl,
    ) -> Result<LifecycleResult> {
        self.call(Operation::Lifecycle, request, control).await
    }
}
