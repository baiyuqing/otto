//! Exact plan line, panel rows, elapsed column and description cut.

use chrono::TimeDelta;
use otto_transcript::{PlanStatus, PlanStep};

use super::*;

fn step(text: &str, status: PlanStatus) -> PlanStep {
    PlanStep {
        text: text.into(),
        status,
    }
}

/// A queued task with no creation time, so its row text does not depend
/// on the clock: marker `○`, elapsed `0s`.
fn queued(id: &str) -> Task {
    Task {
        id: id.into(),
        name: "review".into(),
        description: format!("check {id}"),
        status: TaskStatus::Queued,
        ..Task::default()
    }
}

/// The row a queued task from [`queued`] draws in a panel of these tasks.
fn queued_row(id: &str) -> String {
    format!("○ {id:<4} review ? in:     - out:     -     0s  check {id}")
}

fn drawn(panel: TaskPanel<'_>, area: Rect, buffer_height: u16) -> Vec<String> {
    let mut buffer = Buffer::empty(Rect::new(0, 0, area.width, buffer_height));
    panel.render(area, &mut buffer);
    (0..buffer_height)
        .map(|y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn line_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

#[test]
fn the_plan_line_counts_completed_steps_and_names_the_step_in_progress() {
    assert_eq!(plan_line(&[]), None);
    assert_eq!(
        plan_line(&[
            step("design", PlanStatus::Completed),
            step("build", PlanStatus::InProgress),
            step("ship", PlanStatus::Pending),
        ])
        .as_deref(),
        Some("Plan 1/3 · build")
    );
    assert_eq!(
        plan_line(&[
            step("design", PlanStatus::Completed),
            step("build", PlanStatus::Completed),
        ])
        .as_deref(),
        Some("Plan 2/2")
    );
}

/// The plan line takes the first row; the task rows start below it and
/// stay inside the panel area.
#[test]
fn the_plan_line_takes_the_first_row_and_tasks_fill_only_the_rest() {
    let tasks = [queued("t1"), queued("t2")];
    let panel = TaskPanel {
        plan: Some("Plan 0/1 · build".into()),
        tasks: tasks.iter().collect(),
        now: chrono::Utc::now(),
    };

    let rows = drawn(panel, Rect::new(0, 0, 60, 2), 4);

    assert_eq!(rows, ["Plan 0/1 · build", &queued_row("t1"), "", ""]);
}

/// A panel squeezed to no rows draws nothing, not even the plan line.
#[test]
fn a_panel_without_rows_draws_nothing() {
    let tasks = [queued("t1")];
    let panel = TaskPanel {
        plan: Some("Plan 0/1 · build".into()),
        tasks: tasks.iter().collect(),
        now: chrono::Utc::now(),
    };

    let rows = drawn(panel, Rect::new(0, 0, 60, 0), 2);

    assert_eq!(rows, ["", ""]);
}

/// Exactly four tasks use four rows; the `+N more` row appears only with
/// more than four.
#[test]
fn four_tasks_take_four_rows_and_five_show_a_more_row() {
    let four: Vec<Task> = (1..=4).map(|i| queued(&format!("t{i}"))).collect();
    let panel = TaskPanel {
        plan: None,
        tasks: four.iter().collect(),
        now: chrono::Utc::now(),
    };
    assert_eq!(
        drawn(panel, Rect::new(0, 0, 60, 4), 4),
        [
            queued_row("t1"),
            queued_row("t2"),
            queued_row("t3"),
            queued_row("t4")
        ]
    );

    let five: Vec<Task> = (1..=5).map(|i| queued(&format!("t{i}"))).collect();
    let panel = TaskPanel {
        plan: None,
        tasks: five.iter().collect(),
        now: chrono::Utc::now(),
    };
    assert_eq!(
        drawn(panel, Rect::new(0, 0, 60, 4), 4),
        [
            queued_row("t1"),
            queued_row("t2"),
            queued_row("t3"),
            "+2 more".to_string()
        ]
    );
}

/// A running task counts from its start, a queued task from its creation.
#[test]
fn elapsed_counts_from_the_start_when_running_and_from_creation_when_queued() {
    let now = chrono::Utc::now();
    let mut running = Task {
        id: "t1".into(),
        name: "review".into(),
        description: "check".into(),
        status: TaskStatus::Running,
        created_at: Some(now - TimeDelta::seconds(90)),
        started_at: Some(now - TimeDelta::seconds(5)),
        ..Task::default()
    };
    let columns = panel_columns(&[&running]);
    // 5 s at the 100 ms spinner cadence is frame 50, the first frame again.
    assert_eq!(
        line_text(&panel_row_line(&running, now, 80, columns)),
        "⠋ t1   review ? in:     - out:     -     5s  check"
    );

    running.status = TaskStatus::Queued;
    assert_eq!(
        line_text(&panel_row_line(&running, now, 80, columns)),
        "○ t1   review ? in:     - out:     -  1m30s  check"
    );
}

/// The description is cut to the columns left after the fixed prefix,
/// between characters and without an ellipsis.
#[test]
fn the_description_is_cut_to_the_remaining_columns() {
    let now = chrono::Utc::now();
    let mut task = queued("t1");
    let prefix = "○ t1   review ? in:     - out:     -     0s  ";
    let width = (UnicodeWidthStr::width(prefix) + 5) as u16;
    let columns = panel_columns(&[&task]);

    task.description = "abcdefghij".into();
    assert_eq!(
        line_text(&panel_row_line(&task, now, width, columns)),
        format!("{prefix}abcde")
    );
    task.description = "abcde".into();
    assert_eq!(
        line_text(&panel_row_line(&task, now, width, columns)),
        format!("{prefix}abcde")
    );
    // A two-column character that would end past the limit is left out.
    task.description = "一二三".into();
    assert_eq!(
        line_text(&panel_row_line(&task, now, width, columns)),
        format!("{prefix}一二")
    );
}
