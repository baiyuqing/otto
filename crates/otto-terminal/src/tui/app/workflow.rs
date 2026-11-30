//! Workflow reads use dedicated ticket lanes: a lightweight activity hint on
//! chat and a full snapshot only while the read-only workflow page is visible.
use super::*;

pub(super) const PAGE_SURFACE: u64 = u64::MAX - 2;
pub(super) const ACTIVITY_SURFACE: u64 = u64::MAX - 3;
const PAGE_REFRESH: Duration = Duration::from_millis(500);
const ACTIVITY_REFRESH: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) enum Route {
    #[default]
    Chat,
    Page(Box<super::super::workflow_observer::Page>),
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activity {
    #[default]
    Unknown,
    Known {
        running: usize,
        waiting: usize,
    },
}

#[derive(Default)]
pub(crate) struct Workflow {
    pub route: Route,
    pub activity: Activity,
    pub(super) page_refreshed: Option<Instant>,
    pub(super) activity_refreshed: Option<Instant>,
    scope: (String, String),
    requested_run: Option<String>,
}

impl App {
    pub(crate) fn workflow_page(&self) -> Option<&super::super::workflow_observer::Page> {
        match &self.workflow.route {
            Route::Chat => None,
            Route::Page(page) => Some(page.as_ref()),
        }
    }

    pub(super) fn workflow_reset_scope(&mut self) {
        let scope = (self.info.workspace.clone(), self.info.session_id.clone());
        if self.workflow.scope != scope {
            self.workflow.scope = scope;
            self.workflow_invalidate_reads();
        }
    }

    pub(crate) fn workflow_invalidate_reads(&mut self) {
        self.workflow.activity = Activity::Unknown;
        self.workflow.activity_refreshed = None;
        self.workflow.page_refreshed = None;
        self.workflow.requested_run = None;
        if matches!(self.workflow.route, Route::Page(_)) {
            self.workflow.route = Route::Page(Box::default());
            self.workflow_connection_error();
        }
        self.invalidate_workflow(PAGE_SURFACE);
        self.invalidate_workflow(ACTIVITY_SURFACE);
    }

    fn workflow_connection_error(&mut self) {
        if !self.connected
            && let Route::Page(page) = &mut self.workflow.route
        {
            page.set_error("Disconnected; reconnect to refresh workflows".into());
        }
    }

    fn invalidate_workflow(&mut self, surface: u64) {
        if let Some(generation) = self.generations.get_mut(&surface) {
            *generation = generation.wrapping_add(1);
        }
        self.pending.retain(|(id, _)| *id != surface);
        self.requests
            .retain(|(ticket, _)| ticket.surface != surface);
    }

    pub(crate) fn workflow_open(&mut self) {
        self.workflow_reset_scope();
        self.workflow.route = Route::Page(Box::default());
        self.workflow_connection_error();
        self.observer.active = false;
        self.invalidate_workflow(PAGE_SURFACE);
        self.workflow.page_refreshed = None;
        self.poll_workflow();
    }

    pub(crate) fn workflow_close(&mut self) {
        self.workflow.route = Route::Chat;
        self.workflow.page_refreshed = None;
        self.invalidate_workflow(PAGE_SURFACE);
    }

    pub(crate) fn workflow_key(&mut self, key: KeyCode) {
        let Route::Page(page) = &mut self.workflow.route else {
            return;
        };
        match page.key(key) {
            super::super::workflow_observer::Action::None => {}
            super::super::workflow_observer::Action::Close => self.workflow_close(),
            super::super::workflow_observer::Action::Refresh => {
                // Coalesce repeated refresh/selection keys behind an in-flight read.
                self.workflow.page_refreshed = None;
                self.poll_workflow();
            }
        }
    }

    pub(crate) fn poll_workflow(&mut self) {
        self.workflow_reset_scope();
        if !self.connected || !self.session_changes.is_empty() {
            return;
        }
        let now = Instant::now();
        if matches!(self.workflow.route, Route::Page(_))
            && !self.pending.iter().any(|(id, _)| *id == PAGE_SURFACE)
            && self
                .workflow
                .page_refreshed
                .is_none_or(|at| now.duration_since(at) >= PAGE_REFRESH)
        {
            self.workflow.page_refreshed = Some(now);
            let selected = self.workflow_page().and_then(|page| page.selected_run());
            self.workflow.requested_run = selected.clone();
            self.enqueue(PAGE_SURFACE, Request::WorkflowObserver(selected));
        }
        if !self.pending.iter().any(|(id, _)| *id == ACTIVITY_SURFACE)
            && self
                .workflow
                .activity_refreshed
                .is_none_or(|at| now.duration_since(at) >= ACTIVITY_REFRESH)
        {
            self.workflow.activity_refreshed = Some(now);
            self.enqueue(ACTIVITY_SURFACE, Request::WorkflowActivity);
        }
    }

    pub(super) fn complete_workflow(&mut self, completion: Completion) -> bool {
        let ticket = completion.ticket;
        if !self.pending.remove(&(ticket.surface, ticket.generation))
            || self.generations.get(&ticket.surface) != Some(&ticket.generation)
            || ticket.workspace != self.info.workspace
            || ticket.session != self.info.session_id
            || !self.session_changes.is_empty()
            || !self.connected
        {
            return false;
        }
        if ticket.surface == ACTIVITY_SURFACE {
            let next = match completion.result {
                Ok(Reply::WorkflowActivity { running, waiting }) => {
                    Activity::Known { running, waiting }
                }
                _ => Activity::Unknown,
            };
            let changed = self.workflow.activity != next;
            self.workflow.activity = next;
            return changed;
        }
        let Route::Page(page) = &mut self.workflow.route else {
            return false;
        };
        if page.selected_run() != self.workflow.requested_run {
            self.workflow.page_refreshed = None;
            return false;
        }
        match completion.result {
            Ok(Reply::WorkflowObserver(snapshot)) => page.apply(snapshot),
            Err(error) => page.set_error(error),
            _ => page.set_error("Invalid workflow response; retry or reconnect".into()),
        }
        true
    }
}
