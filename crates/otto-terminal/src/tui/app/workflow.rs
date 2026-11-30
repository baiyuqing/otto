//! Workflow reads use two ticket lanes. The list lane runs while the chat view
//! shows the activity hint (counts only) and while the workflow page is open
//! (up to `PAGE_RUN_LIMIT` runs). The run lane reads the selected run's detail
//! and runs only while the page is open with a selected run. The step and
//! timeline lanes are in `workflow_detail.rs`.
use super::*;

pub(super) const RUN_SURFACE: u64 = u64::MAX - 2;
pub(super) const LIST_SURFACE: u64 = u64::MAX - 3;
const RUN_REFRESH: Duration = Duration::from_millis(500);
const LIST_REFRESH: Duration = Duration::from_secs(2);
/// Largest list size the server accepts; the page asks for all of it.
const PAGE_RUN_LIMIT: usize = 100;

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

/// The run whose detail the run lane last requested.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(super) enum RunRead {
    #[default]
    NotRequested,
    Requested(String),
}

#[derive(Default)]
pub(crate) struct Workflow {
    pub route: Route,
    pub activity: Activity,
    pub(super) run_refreshed: Option<Instant>,
    pub(super) list_refreshed: Option<Instant>,
    scope: (String, String),
    run_read: RunRead,
    pub(super) detail_lanes: super::workflow_detail::DetailLanes,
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
        self.workflow.list_refreshed = None;
        self.workflow.run_refreshed = None;
        self.workflow.run_read = RunRead::NotRequested;
        if matches!(self.workflow.route, Route::Page(_)) {
            self.workflow.route = Route::Page(Box::default());
            self.workflow_connection_error();
        }
        self.invalidate_workflow(RUN_SURFACE);
        self.invalidate_workflow(LIST_SURFACE);
        self.workflow_detail_reset();
    }

    fn workflow_connection_error(&mut self) {
        if !self.connected
            && let Route::Page(page) = &mut self.workflow.route
        {
            page.set_error("Disconnected; reconnect to refresh workflows".into());
        }
    }

    pub(super) fn invalidate_workflow(&mut self, surface: u64) {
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
        // A list read issued for the chat view carries limit 0; replace it.
        self.invalidate_workflow(LIST_SURFACE);
        self.invalidate_workflow(RUN_SURFACE);
        self.workflow.list_refreshed = None;
        self.workflow.run_refreshed = None;
        self.workflow.run_read = RunRead::NotRequested;
        self.workflow_detail_reset();
        self.poll_workflow();
    }

    pub(crate) fn workflow_close(&mut self) {
        self.workflow.route = Route::Chat;
        self.workflow.run_refreshed = None;
        self.workflow.run_read = RunRead::NotRequested;
        self.invalidate_workflow(RUN_SURFACE);
        // A list read issued for the page carries limit 100; replace it.
        self.invalidate_workflow(LIST_SURFACE);
        self.workflow.list_refreshed = None;
        self.workflow_detail_reset();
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
                self.workflow.run_refreshed = None;
                self.workflow.list_refreshed = None;
                self.poll_workflow();
            }
        }
        // Any key can change the selected step or open the timeline.
        self.poll_workflow_detail();
    }

    pub(crate) fn poll_workflow(&mut self) {
        self.workflow_reset_scope();
        if !self.connected || !self.session_changes.is_empty() {
            return;
        }
        self.poll_workflow_list();
        self.poll_workflow_run();
        self.poll_workflow_detail();
    }

    fn poll_workflow_list(&mut self) {
        let now = Instant::now();
        if self.pending.iter().any(|(id, _)| *id == LIST_SURFACE)
            || !self
                .workflow
                .list_refreshed
                .is_none_or(|at| now.duration_since(at) >= LIST_REFRESH)
        {
            return;
        }
        self.workflow.list_refreshed = Some(now);
        let limit = match self.workflow.route {
            Route::Chat => 0,
            Route::Page(_) => PAGE_RUN_LIMIT,
        };
        self.enqueue(LIST_SURFACE, Request::WorkflowRuns { limit });
    }

    fn poll_workflow_run(&mut self) {
        let Some(run) = self.workflow_page().and_then(|page| page.selected_run()) else {
            return;
        };
        let now = Instant::now();
        if self.pending.iter().any(|(id, _)| *id == RUN_SURFACE)
            || !self
                .workflow
                .run_refreshed
                .is_none_or(|at| now.duration_since(at) >= RUN_REFRESH)
        {
            return;
        }
        self.workflow.run_refreshed = Some(now);
        self.workflow.run_read = RunRead::Requested(run.clone());
        self.enqueue(RUN_SURFACE, Request::WorkflowRun(run));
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
        match ticket.surface {
            LIST_SURFACE => return self.complete_workflow_list(completion.result),
            super::workflow_detail::STEP_SURFACE => {
                return self.complete_workflow_step(completion.result);
            }
            super::workflow_detail::TRANSCRIPT_SURFACE => {
                return self.complete_workflow_transcript(completion.result);
            }
            super::workflow_detail::TIMELINE_SURFACE => {
                return self.complete_workflow_timeline(completion.result);
            }
            _ => {}
        }
        self.complete_workflow_run(completion.result)
    }

    fn complete_workflow_list(&mut self, result: Result<Reply, String>) -> bool {
        let list = match result {
            Ok(Reply::WorkflowRuns(list)) => Ok(list),
            Ok(_) => Err("Invalid workflow response; retry or reconnect".to_string()),
            Err(error) => Err(error),
        };
        let next = match &list {
            Ok(list) => Activity::Known {
                running: list.running,
                waiting: list.waiting,
            },
            Err(_) => Activity::Unknown,
        };
        // On the chat view only a changed hint needs a redraw.
        let changed = self.workflow.activity != next;
        self.workflow.activity = next;
        let Route::Page(page) = &mut self.workflow.route else {
            return changed;
        };
        match list {
            Ok(list) => page.apply_runs(list),
            Err(error) => page.set_error(error),
        }
        // A newly selected run needs its detail without waiting for the interval.
        if let Some(run) = page.selected_run()
            && self.workflow.run_read != RunRead::Requested(run)
        {
            self.workflow.run_refreshed = None;
        }
        self.poll_workflow_run();
        true
    }

    fn complete_workflow_run(&mut self, result: Result<Reply, String>) -> bool {
        let Route::Page(page) = &mut self.workflow.route else {
            return false;
        };
        let current = page.selected_run().map(RunRead::Requested);
        if current.as_ref() != Some(&self.workflow.run_read) {
            self.workflow.run_refreshed = None;
            return false;
        }
        match result {
            Ok(Reply::WorkflowRun { run, detail }) => page.apply_detail(&run, detail),
            Err(error) => page.set_error(error),
            _ => page.set_error("Invalid workflow response; retry or reconnect".into()),
        }
        // A new detail can name a different selected step.
        self.poll_workflow_detail();
        true
    }
}
