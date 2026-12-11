//! Local workspace inventory and evidence from this session's last sent request.

use std::fmt;
use std::sync::Arc;

use chrono::Utc;
use otto_core::agent::context_report::{
    WorkspaceRecallItem, WorkspaceRecallSnapshot, WorkspaceRecallStatus,
};
use otto_core::agent::memory::{RecordLifecycle, RecordStatus};

use super::{Controller, Runner};
use crate::memory::{self, ErrorKind, ListRequest, RecordRef, Scope};

const PAGE_SIZE: usize = 20;
const NO_COMPARISON: &str = "Cannot compare with the last sent request";
const NATIVE_STRATEGY: &str = "Built-in file memory: standing preferences separately; other records by scope and update time within the record and token budgets, not by keyword.";
const EXTERNAL_STRATEGY: &str = "External memory: selection strategy unknown.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceMemoryPage {
    pub scope: String,
    pub strategy: String,
    /// `ready`, `disabled`, `unavailable`, or `unsupported` (external inventory).
    pub inventory_state: String,
    pub rows: Vec<WorkspaceMemoryRow>,
    pub hidden_rows: usize,
    /// Opaque cursor for the same workspace; pass back unchanged.
    pub next_cursor: Option<String>,
    pub recent: Option<WorkspaceRecent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceMemoryRow {
    pub id: String,
    pub revision: String,
    pub label: String,
    pub status: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct WorkspaceRecent {
    /// Unix time in milliseconds.
    pub sent_at: i64,
    /// Redacted input provided to recall, not evidence of keyword matching.
    /// Keep collapsed by default and do not log it.
    pub query: Option<String>,
    pub summary: String,
    /// Zero-based position of a verified memory message in the sent context.
    pub position: Option<u32>,
    /// Display-ready metadata and status only, never record bodies.
    pub rows: Vec<String>,
}

impl fmt::Debug for WorkspaceRecent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceRecent")
            .field("sent_at", &self.sent_at)
            .field("summary", &self.summary)
            .field("position", &self.position)
            .field("row_count", &self.rows.len())
            .finish_non_exhaustive()
    }
}

impl Controller {
    /// Read one local page for the controller's adopted workspace scope. No
    /// provider/plugin call, write, or persisted inspection receipt is made.
    pub fn workspace_memory_page(
        &self,
        cursor: Option<&str>,
    ) -> Result<WorkspaceMemoryPage, String> {
        let Some(runner) = self.workspace_inspector_runner() else {
            return Ok(empty_page(
                String::new(),
                "unavailable",
                "Memory is unavailable.",
            ));
        };
        let workspace = self.workspace_memory_scope();
        let wiring = self.memory_wiring();
        let scope = runner.redact_text(&workspace.id);
        let snapshot = runner.workspace_recall_snapshot();
        let mut page = if wiring.usable && wiring.external() {
            let state = if runner
                .memory_client
                .as_ref()
                .is_some_and(|client| !client.is_closed())
            {
                "unsupported"
            } else {
                "unavailable"
            };
            let mut page = empty_page(scope, state, EXTERNAL_STRATEGY);
            page.recent = snapshot.as_deref().map(|snapshot| {
                let user = wiring.extension.as_ref().map_or_else(
                    || wiring.user_scope.clone(),
                    |extension| {
                        Scope::new(&extension.user_scope.namespace, &extension.user_scope.id)
                    },
                );
                recent(snapshot, workspace, &user, false, &[], |raw| {
                    runner.redact_text(raw)
                })
            });
            page
        } else {
            let selected = native_selections(snapshot.as_deref(), workspace, &wiring.user_scope);
            let request = ListRequest {
                scopes: vec![workspace.clone()],
                limit: PAGE_SIZE,
                cursor: cursor.unwrap_or_default().into(),
                now: Utc::now(),
                // Keep the management cursor semantics (independent of wall
                // time); the read-only store path checks current eligibility.
                include_expired: true,
                ..ListRequest::default()
            };
            let inventory = if wiring.usable {
                wiring
                    .service
                    .workspace_inventory(&request, &selected.references)
            } else {
                // Preserve the null service's disabled/unavailable category.
                Err(wiring
                    .service
                    .identity()
                    .err()
                    .unwrap_or_else(|| memory::Error::new(ErrorKind::Unavailable)))
            };
            let (mut page, statuses) = match inventory {
                Ok((inventory, statuses)) => {
                    let mut page = empty_page(scope, "ready", NATIVE_STRATEGY);
                    let total = inventory.records.len();
                    page.rows = inventory
                        .records
                        .into_iter()
                        .filter_map(|record| {
                            let id = record.id;
                            if runner.redact_text(&id) != id {
                                return None;
                            }
                            let revision = record.revision.to_string();
                            let status = comparison(snapshot.as_deref(), workspace, &id, &revision);
                            let safe_part = |value: &str| {
                                !value.is_empty()
                                    && value.len() <= 96
                                    && value
                                        .bytes()
                                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                                    && !record.text.contains(value)
                                    && runner.redact_text(value) == value
                            };
                            let label = [&record.kind[..], &record.key[..]]
                                .into_iter()
                                .filter(|s| safe_part(s))
                                .chain(std::iter::once(id.as_str()))
                                .collect::<Vec<_>>()
                                .join(" · ");
                            Some(WorkspaceMemoryRow {
                                id,
                                revision,
                                label,
                                status,
                            })
                        })
                        .collect();
                    page.hidden_rows = total - page.rows.len();
                    page.next_cursor =
                        (!inventory.next_cursor.is_empty()).then_some(inventory.next_cursor);
                    (page, statuses)
                }
                Err(error) if error.is(ErrorKind::InvalidCursor) => {
                    return Err("Invalid workspace memory cursor; refresh the inventory.".into());
                }
                Err(error) if error.is(ErrorKind::Disabled) => (
                    empty_page(scope, "disabled", "Memory is disabled."),
                    Vec::new(),
                ),
                Err(_) => {
                    let strategy = if wiring.usable {
                        NATIVE_STRATEGY
                    } else {
                        "Memory is unavailable."
                    };
                    (empty_page(scope, "unavailable", strategy), Vec::new())
                }
            };
            page.recent = snapshot.as_deref().map(|snapshot| {
                recent(
                    snapshot,
                    workspace,
                    &wiring.user_scope,
                    true,
                    &selected.align(&statuses),
                    |raw| runner.redact_text(raw),
                )
            });
            page
        };
        if !self.workspace_inspector_still_current(&runner) {
            // Do not carry a session's snapshot across a concurrent replacement.
            page = empty_page(
                String::new(),
                "unavailable",
                "Session changed; refresh the inventory.",
            );
        }
        Ok(page)
    }

    /// Show only guarded text from an effective, same-revision record in the
    /// current workspace. A changed, missing, inactive or unsupported record
    /// returns `None`, never a historical body.
    pub fn workspace_memory_detail(
        &self,
        id: &str,
        revision: &str,
    ) -> Result<Option<String>, String> {
        let Some(runner) = self.workspace_inspector_runner() else {
            return Ok(None);
        };
        let wiring = self.memory_wiring();
        if !wiring.usable
            || wiring.external()
            || !valid_native_id(id)
            || runner.redact_text(id) != id
            || native_revision(revision).is_none()
        {
            return Ok(None);
        }
        let reference = RecordRef {
            scope: self.workspace_memory_scope().clone(),
            id: id.into(),
        };
        let body = wiring
            .service
            .workspace_detail(&reference, revision)
            .map_err(|_| "Cannot verify the current workspace memory record.".to_string())?;
        if !self.workspace_inspector_still_current(&runner) {
            return Ok(None);
        }
        Ok(body.map(|text| runner.redact_text(&text)))
    }

    /// Re-read only the active runner's redacted recall input, without reading inventory.
    pub fn workspace_memory_query(&self, sent_at: i64) -> Option<String> {
        let runner = self.workspace_inspector_runner()?;
        let snapshot = runner.workspace_recall_snapshot()?;
        if snapshot.sent_at != sent_at || !self.workspace_inspector_still_current(&runner) {
            return None;
        }
        snapshot.query.clone()
    }

    fn workspace_inspector_runner(&self) -> Option<Arc<Runner>> {
        let state = self.lock();
        if !self.dynamic_content() || state.is_closed() {
            return None;
        }
        let runner = &state.current.as_ref()?.runner;
        runner.allows_dynamic_content().then(|| Arc::clone(runner))
    }

    fn workspace_inspector_still_current(&self, runner: &Arc<Runner>) -> bool {
        let state = self.lock();
        !state.is_closed()
            && state
                .current
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(&current.runner, runner))
    }
}

fn empty_page(scope: String, state: &str, strategy: &str) -> WorkspaceMemoryPage {
    WorkspaceMemoryPage {
        scope,
        strategy: strategy.into(),
        inventory_state: state.into(),
        rows: Vec::new(),
        hidden_rows: 0,
        next_cursor: None,
        recent: None,
    }
}

fn matches_scope(item: &WorkspaceRecallItem, scope: &Scope) -> bool {
    item.scope.namespace == scope.namespace && item.scope.id == scope.id
}

fn valid_native_id(id: &str) -> bool {
    memory::files::valid_evidence_id(id)
}

fn native_revision(revision: &str) -> Option<u64> {
    let value: u64 = revision.parse().ok()?;
    (value != 0 && value.to_string() == revision).then_some(value)
}

#[derive(Default)]
struct NativeSelections {
    references: Vec<RecordRef>,
    indexes: Vec<usize>,
}

impl NativeSelections {
    fn align(self, statuses: &[RecordLifecycle]) -> Vec<(usize, &RecordLifecycle)> {
        self.indexes.into_iter().zip(statuses).collect()
    }
}

fn native_selections(
    snapshot: Option<&WorkspaceRecallSnapshot>,
    workspace: &Scope,
    user: &Scope,
) -> NativeSelections {
    let mut selected = NativeSelections::default();
    if let Some(snapshot) = snapshot.filter(|snap| snap.status == WorkspaceRecallStatus::Returned) {
        for (index, item) in snapshot.records.iter().enumerate() {
            let scope = if matches_scope(item, workspace) {
                workspace
            } else if matches_scope(item, user) {
                user
            } else {
                continue;
            };
            if valid_native_id(&item.id)
                && item.revision.as_deref().and_then(native_revision).is_some()
            {
                selected.references.push(RecordRef {
                    scope: scope.clone(),
                    id: item.id.clone(),
                });
                selected.indexes.push(index);
            }
        }
    }
    selected
}

fn comparison(
    snapshot: Option<&WorkspaceRecallSnapshot>,
    scope: &Scope,
    id: &str,
    revision: &str,
) -> String {
    let Some(snapshot) = snapshot.filter(|snap| snap.status == WorkspaceRecallStatus::Returned)
    else {
        return NO_COMPARISON.into();
    };
    let mut matching = snapshot
        .records
        .iter()
        .filter(|item| item.id == id && matches_scope(item, scope));
    let Some(prior) = matching.next() else {
        // If a native binding did not identify a returned workspace row, it
        // is unsafe to claim a current revision was absent from the list.
        return if snapshot.records.iter().any(|item| {
            matches_scope(item, scope)
                && (!valid_native_id(&item.id)
                    || item.revision.as_deref().and_then(native_revision).is_none())
        }) {
            NO_COMPARISON.into()
        } else {
            "Current revision was not in the recall results".into()
        };
    };
    let Some(prior_revision) = prior
        .revision
        .as_deref()
        .filter(|rev| native_revision(rev).is_some())
    else {
        return NO_COMPARISON.into();
    };
    if matching.next().is_some() {
        return NO_COMPARISON.into();
    }
    if prior_revision == revision {
        return with_notice(send_status(prior.sent).into(), prior.updated_notice);
    }
    with_notice(
        format!(
            "Current revision not compared; rev {prior_revision}: {}",
            send_status(prior.sent)
        ),
        prior.updated_notice,
    )
}

fn send_status(sent: Option<bool>) -> &'static str {
    match sent {
        Some(true) => "Body sent",
        Some(false) => "Returned; body not sent",
        None => "Returned; could not verify body was sent",
    }
}

fn with_notice(mut status: String, notice: Option<bool>) -> String {
    if notice == Some(true) {
        status.push_str("; update notice sent");
    }
    status
}

fn lifecycle(recalled: &WorkspaceRecallItem, current: Option<&RecordLifecycle>) -> &'static str {
    match current.map(|entry| &entry.status) {
        Some(RecordStatus::Active)
            if current.and_then(|entry| entry.revision.as_deref())
                != recalled.revision.as_deref() =>
        {
            "current revision differs"
        }
        Some(RecordStatus::Active) => "active now",
        Some(RecordStatus::NeedsReview) => "needs review now",
        Some(RecordStatus::Expired) => "expired now",
        Some(RecordStatus::Forgotten) => "forgotten",
        Some(RecordStatus::Superseded { .. }) => "superseded",
        Some(RecordStatus::Retracted) => "retracted",
        Some(RecordStatus::Unknown) | None => "current lifecycle unknown",
    }
}

fn recent(
    snapshot: &WorkspaceRecallSnapshot,
    workspace: &Scope,
    user: &Scope,
    native: bool,
    statuses: &[(usize, &RecordLifecycle)],
    redact: impl Fn(&str) -> String,
) -> WorkspaceRecent {
    let summary = match snapshot.status {
        WorkspaceRecallStatus::NotRun => "Automatic recall was not run for this request.".into(),
        WorkspaceRecallStatus::Failed => "Automatic recall failed for this request.".into(),
        WorkspaceRecallStatus::Returned => {
            let returned = snapshot.records.len();
            if returned != 0
                && snapshot.records.iter().all(|record| match record.sent {
                    Some(false) => true,
                    Some(true) => snapshot.position.is_some(),
                    None => false,
                })
            {
                let sent = snapshot
                    .records
                    .iter()
                    .filter(|record| record.sent == Some(true))
                    .count();
                let unit = if sent == 1 {
                    "record body"
                } else {
                    "record bodies"
                };
                format!("Returned {returned} records; verified {sent} {unit} sent.")
            } else if returned == 0 {
                "Automatic recall returned no records.".into()
            } else {
                format!("Returned {returned} records; total bodies sent could not be verified.")
            }
        }
    };
    let rows = if snapshot.status == WorkspaceRecallStatus::Returned {
        snapshot
            .records
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let scope = if matches_scope(item, workspace) && !item.id.is_empty() {
                    "Workspace"
                } else if matches_scope(item, user) && !item.id.is_empty() {
                    "User"
                } else {
                    "Scope unverified"
                };
                let selection = if !native || scope == "Scope unverified" {
                    "selection unknown"
                } else if item.standing {
                    "standing"
                } else {
                    "scope and update time"
                };
                let display_id = |value: &str| {
                    valid_native_id(value)
                        || (!native
                            && otto_core::memory::valid_opaque_id(
                                value,
                                otto_core::memory::MAX_ID_BYTES,
                            ))
                };
                let reference = if display_id(&item.id) && (scope != "Scope unverified" || !native)
                {
                    let mut reference = redact(&item.id);
                    if let Some(revision) = item.revision.as_deref().filter(|rev| {
                        if native {
                            native_revision(rev).is_some()
                        } else {
                            display_id(rev)
                        }
                    }) {
                        reference.push_str(" rev ");
                        reference.push_str(&redact(revision));
                    }
                    reference
                } else if !native && item.id.is_empty() {
                    "Plugin did not provide a reference".into()
                } else {
                    "Record reference unavailable".into()
                };
                let status = with_notice(send_status(item.sent).into(), item.updated_notice);
                let now = statuses
                    .iter()
                    .find_map(|(row, status)| (*row == index).then_some(*status));
                format!(
                    "{reference} · {scope} · {selection} · {status} · {}",
                    lifecycle(item, now)
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    WorkspaceRecent {
        sent_at: snapshot.sent_at,
        query: snapshot.query.clone(),
        summary,
        position: (snapshot.status == WorkspaceRecallStatus::Returned)
            .then_some(snapshot.position)
            .flatten(),
        rows,
    }
}

#[cfg(test)]
mod tests;
