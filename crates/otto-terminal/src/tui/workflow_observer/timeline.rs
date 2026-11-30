//! Event timeline of one run: read state, fetch decision, scrolling and view.
use std::cell::Cell;

use otto::workflow::observer::{Event, EventPage};
use ratatui::{Frame, layout::Rect, style::Color, text::Span};

use super::{
    ACCENT, Page, View,
    text::{Clock, fit, put, put_line, status_style},
};

/// Newest events kept per run.
const MAX_EVENTS: usize = 200;

/// What the timeline lane does for the shown timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TimelineFetch {
    /// The timeline view is not shown.
    None,
    /// Events with seq > `after`; `immediate` when nothing is loaded yet for
    /// this run or the previous page reported `more`.
    From {
        run: String,
        after: i64,
        immediate: bool,
    },
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TimelineScroll {
    /// Follow the newest events at the bottom.
    #[default]
    Tail,
    /// The first shown row is event `row` (0 is the oldest kept event).
    At(usize),
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub(super) enum TimelineRead {
    /// No reply received for this run yet.
    #[default]
    Empty,
    Loaded,
    NotFound,
    Failed(String),
}

#[derive(Default)]
pub(super) struct Timeline {
    pub(super) run: Option<String>,
    pub(super) events: Vec<Event>,
    pub(super) next_after: i64,
    pub(super) more: bool,
    pub(super) read: TimelineRead,
    pub(super) scroll: TimelineScroll,
    /// Event count and event rows of the last render, used by PgUp/PgDn.
    pub(super) total: Cell<usize>,
    pub(super) rows: Cell<usize>,
}

impl Page {
    /// Called when the timeline view opens: another run starts from 0, the
    /// same run continues from its cursor.
    pub(super) fn open_timeline(&mut self) {
        if self.timeline.run != self.run {
            self.timeline = Timeline {
                run: self.run.clone(),
                ..Timeline::default()
            };
        }
        self.timeline.scroll = TimelineScroll::Tail;
    }

    pub(crate) fn timeline_fetch(&self) -> TimelineFetch {
        let (View::Timeline, Some(run)) = (self.view, self.run.as_ref()) else {
            return TimelineFetch::None;
        };
        let t = &self.timeline;
        if t.run.as_ref() == Some(run) {
            TimelineFetch::From {
                run: run.clone(),
                after: t.next_after,
                immediate: t.more || t.read == TimelineRead::Empty,
            }
        } else {
            TimelineFetch::From {
                run: run.clone(),
                after: 0,
                immediate: true,
            }
        }
    }

    pub(crate) fn apply_events(&mut self, run: &str, page: Option<EventPage>) {
        let t = &mut self.timeline;
        if t.run.as_deref() != Some(run) {
            return;
        }
        let Some(page) = page else {
            t.read = TimelineRead::NotFound;
            return;
        };
        let mut last = t.events.last().map(|e| e.seq);
        for event in page.events {
            if last.is_none_or(|seq| event.seq > seq) {
                last = Some(event.seq);
                t.events.push(event);
            }
        }
        let dropped = t.events.len().saturating_sub(MAX_EVENTS);
        if dropped > 0 {
            t.events.drain(..dropped);
            // Keep a pinned view on the same events.
            if let TimelineScroll::At(row) = t.scroll {
                t.scroll = TimelineScroll::At(row.saturating_sub(dropped));
            }
        }
        t.next_after = page.next_after;
        t.more = page.more;
        t.read = TimelineRead::Loaded;
    }

    pub(crate) fn set_timeline_error(&mut self, run: &str, message: String) {
        if self.timeline.run.as_deref() == Some(run) {
            self.timeline.read = TimelineRead::Failed(message);
        }
    }

    pub(super) fn scroll_timeline(&mut self, down: bool) {
        let t = &mut self.timeline;
        let rows = t.rows.get();
        let max_top = t.total.get().saturating_sub(rows);
        if max_top == 0 {
            return;
        }
        let page = rows.saturating_sub(1).max(1);
        let current = match t.scroll {
            TimelineScroll::Tail => max_top,
            TimelineScroll::At(row) => row.min(max_top),
        };
        t.scroll = if down {
            let next = current + page;
            if next >= max_top {
                TimelineScroll::Tail
            } else {
                TimelineScroll::At(next)
            }
        } else {
            TimelineScroll::At(current.saturating_sub(page))
        };
    }

    pub(super) fn render_timeline(&self, frame: &mut Frame<'_>, area: Rect, clock: &Clock) {
        let t = &self.timeline;
        let current = t.run.is_some() && t.run == self.run;
        let run = self.run.as_deref().unwrap_or_default();
        put(
            frame,
            area,
            0,
            0,
            &format!("Events · {}", fit(run, 64)),
            ACCENT,
            false,
        );
        let events: &[Event] = if current { &t.events } else { &[] };
        let read = if current {
            &t.read
        } else {
            &TimelineRead::Empty
        };
        let mut top_row: u16 = 1;
        let status: Option<(String, Color)> = match read {
            TimelineRead::Empty => Some(("Loading events…".to_owned(), Color::DarkGray)),
            TimelineRead::NotFound => Some(("Run not found".to_owned(), Color::Yellow)),
            TimelineRead::Failed(message) => Some((
                format!("Events unavailable: {}", fit(message, 160)),
                Color::Red,
            )),
            TimelineRead::Loaded if events.is_empty() => {
                Some(("No events yet.".to_owned(), Color::DarkGray))
            }
            TimelineRead::Loaded => None,
        };
        if let Some((text, color)) = status {
            put(frame, area, 0, top_row, &text, color, false);
            top_row += 1;
        }
        let rows = (area.height.saturating_sub(top_row)) as usize;
        t.total.set(events.len());
        t.rows.set(rows);
        let max_top = events.len().saturating_sub(rows);
        let first = match t.scroll {
            TimelineScroll::Tail => max_top,
            TimelineScroll::At(row) => row.min(max_top),
        };
        for (i, event) in events.iter().skip(first).take(rows).enumerate() {
            let time = clock.short(&event.occurred_at).unwrap_or_default();
            let step = if event.step_id.is_empty() {
                "run".to_owned()
            } else {
                fit(&event.step_id, 64)
            };
            let text = format!(
                "{time} {step} {} {}",
                fit(&event.kind, 64),
                fit(&event.status, 32)
            );
            put_line(
                frame,
                area,
                0,
                top_row + i as u16,
                vec![Span::styled(text, status_style(&event.status))],
            );
        }
    }
}
