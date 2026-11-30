//! Step, transcript and timeline lanes of the workflow page. They run only
//! while the page is open, with the ticket, generation and scope rules of the
//! list and run lanes in `workflow.rs`. The page decides what to read
//! (`step_fetch`, `transcript_fetch`, `timeline_fetch`); a lane decides when, and keeps the target it requested so
//! an error can be attributed to it.
use super::workflow::Route;
use super::*;
use crate::tui::workflow_observer::{StepFetch, TimelineFetch};

pub(super) const STEP_SURFACE: u64 = u64::MAX - 4;
pub(super) const TIMELINE_SURFACE: u64 = u64::MAX - 5;
pub(super) const TRANSCRIPT_SURFACE: u64 = u64::MAX - 6;
const STEP_REFRESH: Duration = Duration::from_secs(2);
const TRANSCRIPT_REFRESH: Duration = Duration::from_secs(2);
const TIMELINE_REFRESH: Duration = Duration::from_secs(2);
const INVALID_REPLY: &str = "Invalid workflow response; retry or reconnect";

/// The step the step lane last requested.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(super) enum StepLane {
    #[default]
    Idle,
    Requested {
        run: String,
        step: String,
    },
}

/// The step the transcript lane last requested.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(super) enum TranscriptLane {
    #[default]
    Idle,
    Requested {
        run: String,
        step: String,
    },
}

/// The run whose events the timeline lane last requested.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(super) enum TimelineLane {
    #[default]
    Idle,
    Requested {
        run: String,
    },
}

#[derive(Default)]
pub(crate) struct DetailLanes {
    pub(super) step: StepLane,
    pub(super) step_requested: Option<Instant>,
    pub(super) transcript: TranscriptLane,
    pub(super) transcript_requested: Option<Instant>,
    pub(super) timeline: TimelineLane,
    pub(super) timeline_requested: Option<Instant>,
}

impl App {
    /// Drops queued and in-flight reads of both lanes and forgets their state.
    pub(super) fn workflow_detail_reset(&mut self) {
        self.workflow.detail_lanes = DetailLanes::default();
        self.invalidate_workflow(STEP_SURFACE);
        self.invalidate_workflow(TRANSCRIPT_SURFACE);
        self.invalidate_workflow(TIMELINE_SURFACE);
    }

    pub(super) fn poll_workflow_detail(&mut self) {
        self.workflow_reset_scope();
        if !self.connected || !self.session_changes.is_empty() {
            return;
        }
        self.poll_workflow_step();
        self.poll_workflow_transcript();
        self.poll_workflow_timeline();
    }

    fn poll_workflow_step(&mut self) {
        let fetch = self
            .workflow_page()
            .map_or(StepFetch::None, |page| page.step_fetch());
        let (run, step, immediate) = match fetch {
            StepFetch::None => return,
            StepFetch::Now { run, step } => (run, step, true),
            StepFetch::Refresh { run, step } => (run, step, false),
        };
        let lanes = &mut self.workflow.detail_lanes;
        let pending = self.pending.iter().any(|(id, _)| *id == STEP_SURFACE);
        if pending
            && let StepLane::Requested { run: r, step: s } = &lanes.step
            && (r != &run || s != &step)
        {
            // The selection moved; do not wait for the reply about the old step.
            lanes.step = StepLane::Idle;
            self.invalidate_workflow(STEP_SURFACE);
        } else if pending {
            return;
        }
        let lanes = &mut self.workflow.detail_lanes;
        let now = Instant::now();
        if !immediate
            && !lanes
                .step_requested
                .is_none_or(|at| now.duration_since(at) >= STEP_REFRESH)
        {
            return;
        }
        lanes.step_requested = Some(now);
        lanes.step = StepLane::Requested {
            run: run.clone(),
            step: step.clone(),
        };
        self.enqueue(STEP_SURFACE, Request::WorkflowStep { run, step });
    }

    fn poll_workflow_transcript(&mut self) {
        let fetch = self
            .workflow_page()
            .map_or(StepFetch::None, |page| page.transcript_fetch());
        let (run, step, immediate) = match fetch {
            StepFetch::None => return,
            StepFetch::Now { run, step } => (run, step, true),
            StepFetch::Refresh { run, step } => (run, step, false),
        };
        let lanes = &mut self.workflow.detail_lanes;
        let pending = self.pending.iter().any(|(id, _)| *id == TRANSCRIPT_SURFACE);
        if pending
            && let TranscriptLane::Requested { run: r, step: s } = &lanes.transcript
            && (r != &run || s != &step)
        {
            lanes.transcript = TranscriptLane::Idle;
            self.invalidate_workflow(TRANSCRIPT_SURFACE);
        } else if pending {
            return;
        }
        let lanes = &mut self.workflow.detail_lanes;
        let now = Instant::now();
        if !immediate
            && !lanes
                .transcript_requested
                .is_none_or(|at| now.duration_since(at) >= TRANSCRIPT_REFRESH)
        {
            return;
        }
        lanes.transcript_requested = Some(now);
        lanes.transcript = TranscriptLane::Requested {
            run: run.clone(),
            step: step.clone(),
        };
        self.enqueue(
            TRANSCRIPT_SURFACE,
            Request::WorkflowTranscript { run, step },
        );
    }

    fn poll_workflow_timeline(&mut self) {
        let fetch = self
            .workflow_page()
            .map_or(TimelineFetch::None, |page| page.timeline_fetch());
        let TimelineFetch::From {
            run,
            after,
            immediate,
        } = fetch
        else {
            return;
        };
        let lanes = &mut self.workflow.detail_lanes;
        let pending = self.pending.iter().any(|(id, _)| *id == TIMELINE_SURFACE);
        if pending
            && let TimelineLane::Requested { run: r } = &lanes.timeline
            && r != &run
        {
            lanes.timeline = TimelineLane::Idle;
            self.invalidate_workflow(TIMELINE_SURFACE);
        } else if pending {
            return;
        }
        let lanes = &mut self.workflow.detail_lanes;
        let now = Instant::now();
        if !immediate
            && !lanes
                .timeline_requested
                .is_none_or(|at| now.duration_since(at) >= TIMELINE_REFRESH)
        {
            return;
        }
        lanes.timeline_requested = Some(now);
        lanes.timeline = TimelineLane::Requested { run: run.clone() };
        self.enqueue(TIMELINE_SURFACE, Request::WorkflowEvents { run, after });
    }

    pub(super) fn complete_workflow_step(&mut self, result: Result<Reply, String>) -> bool {
        let StepLane::Requested { run, step } =
            std::mem::take(&mut self.workflow.detail_lanes.step)
        else {
            return false;
        };
        let Route::Page(page) = &mut self.workflow.route else {
            return false;
        };
        match result {
            Ok(Reply::WorkflowStep { run, step, detail }) => page.apply_step(&run, &step, detail),
            Ok(_) => page.set_step_error(&run, &step, INVALID_REPLY.into()),
            Err(error) => page.set_step_error(&run, &step, error),
        }
        // A settled or changed step may need another read at once.
        self.poll_workflow_detail();
        true
    }

    pub(super) fn complete_workflow_transcript(&mut self, result: Result<Reply, String>) -> bool {
        let TranscriptLane::Requested { run, step } =
            std::mem::take(&mut self.workflow.detail_lanes.transcript)
        else {
            return false;
        };
        let Route::Page(page) = &mut self.workflow.route else {
            return false;
        };
        match result {
            Ok(Reply::WorkflowTranscript {
                run,
                step,
                transcript,
            }) => page.apply_transcript(&run, &step, transcript),
            Ok(_) => page.set_transcript_error(&run, &step, INVALID_REPLY.into()),
            Err(error) => page.set_transcript_error(&run, &step, error),
        }
        self.poll_workflow_detail();
        true
    }

    pub(super) fn complete_workflow_timeline(&mut self, result: Result<Reply, String>) -> bool {
        let TimelineLane::Requested { run } =
            std::mem::take(&mut self.workflow.detail_lanes.timeline)
        else {
            return false;
        };
        let Route::Page(page) = &mut self.workflow.route else {
            return false;
        };
        match result {
            Ok(Reply::WorkflowEvents { run, page: events }) => page.apply_events(&run, events),
            Ok(_) => page.set_timeline_error(&run, INVALID_REPLY.into()),
            Err(error) => page.set_timeline_error(&run, error),
        }
        // A page that reported `more` is followed by the next one immediately.
        self.poll_workflow_detail();
        true
    }
}
