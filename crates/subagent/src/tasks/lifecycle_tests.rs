//! Status rendering, name rules, provider steps outside the running state and
//! recovered-task import.

use super::*;

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(seconds, 0).expect("a valid timestamp")
}

#[test]
fn task_status_displays_its_status_string() {
    let rendered: Vec<String> = [
        TaskStatus::Queued,
        TaskStatus::Running,
        TaskStatus::Succeeded,
        TaskStatus::Failed,
        TaskStatus::Canceled,
        TaskStatus::Interrupted,
        TaskStatus::Unavailable,
    ]
    .iter()
    .map(|status| status.to_string())
    .collect();
    assert_eq!(
        rendered,
        [
            "queued",
            "running",
            "succeeded",
            "failed",
            "canceled",
            "interrupted",
            "unavailable"
        ]
    );
}

#[test]
fn a_task_name_must_start_with_a_letter_or_digit() {
    for name in ["a", "Z9", "7up", "lint-check_2"] {
        assert!(is_task_name(name), "{name:?} is valid");
    }
    for name in ["", "-lint", "_lint", "lint check", "lint.check"] {
        assert!(!is_task_name(name), "{name:?} is invalid");
    }
    let tasks = Tasks::new();
    let error = tasks
        .add(
            Task {
                name: "-lint".into(),
                ..Task::default()
            },
            None,
            None,
        )
        .expect_err("a leading '-' is invalid");
    assert_eq!(
        error,
        TaskError::Invalid(
            "task \"-lint\" is invalid: 1 to 64 letters, digits, '_' or '-', starting with a letter or digit"
                .into()
        )
    );
}

#[test]
fn only_t_followed_by_one_or_more_digits_is_reserved() {
    for name in ["t1", "t007", "t1234567890"] {
        assert!(is_reserved_task_name(name), "{name:?} is reserved");
    }
    for name in ["t", "tool", "t1a", "ta1", "x1", "T1"] {
        assert!(!is_reserved_task_name(name), "{name:?} is not reserved");
    }
    let tasks = Tasks::new();
    for name in ["t", "tool"] {
        let task = tasks
            .add(
                Task {
                    name: name.into(),
                    ..Task::default()
                },
                None,
                None,
            )
            .expect("a name that is not a task id shape is accepted");
        assert_eq!(task.name, name);
    }
}

#[test]
fn a_provider_step_is_ignored_unless_the_task_is_running() {
    let tasks = Tasks::new();
    let queued = tasks.add(Task::default(), None, None).expect("task");
    let finished = tasks.add(Task::default(), None, None).expect("task");
    tasks.mark_running(&finished.id, at(1));
    tasks.finish(&finished.id, TaskStatus::Succeeded, at(2), "done", "");
    let usage = Usage {
        input_tokens: 10,
        output_tokens: 4,
        ..Usage::default()
    };
    for id in [&queued.id, &finished.id] {
        tasks.record_provider_step(id, usage, "step text", true, true);
    }
    let queued_after = tasks.get(&queued.id).expect("queued task");
    assert_eq!(queued_after.status, TaskStatus::Queued);
    assert_eq!(queued_after.steps, 0);
    assert_eq!(queued_after.usage, Usage::default());
    assert!(!queued_after.usage_present);
    assert_eq!(queued_after.last_text, "");
    let finished_after = tasks.get(&finished.id).expect("finished task");
    assert_eq!(finished_after.status, TaskStatus::Succeeded);
    assert_eq!(finished_after.steps, 0);
    assert_eq!(finished_after.usage, Usage::default());
    assert_eq!(finished_after.last_text, "");
}

fn recovered(id: &str, name: &str) -> Task {
    Task {
        id: id.into(),
        name: name.into(),
        status: TaskStatus::Interrupted,
        ..Task::default()
    }
}

#[test]
fn imported_recovered_names_resolve_and_reject_duplicates() {
    let tasks = Tasks::new();
    tasks
        .import_recovered(recovered("t3", "alpha"))
        .expect("a unique recovered name is accepted");
    assert_eq!(tasks.get("alpha").expect("the name resolves").id, "t3");

    assert_eq!(
        tasks.import_recovered(recovered("t4", "alpha")),
        Err(TaskError::Invalid("duplicate recovered name alpha".into()))
    );
    assert!(tasks.get("t4").is_none(), "a rejected import adds nothing");

    tasks
        .import_recovered(recovered("t5", ""))
        .expect("an unnamed task is accepted");
    tasks
        .import_recovered(recovered("t6", ""))
        .expect("several unnamed tasks are accepted");
    assert!(tasks.get("").is_none(), "an empty name is not registered");

    let error = tasks
        .add(
            Task {
                name: "alpha".into(),
                ..Task::default()
            },
            None,
            None,
        )
        .expect_err("a recovered name stays reserved");
    assert_eq!(error.to_string(), "task \"alpha\" already used by t3");
    let ids: Vec<String> = tasks.list().into_iter().map(|task| task.id).collect();
    assert_eq!(ids, ["t3", "t5", "t6"]);
    assert_eq!(
        tasks.add(Task::default(), None, None).expect("task").id,
        "t7"
    );
}
