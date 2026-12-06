//! Bounded process-local observations shared by automatic agent turns.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use otto_core::agent::memory::{MemoryOutcome, MemoryStage};

use super::Histogram;

const BUCKETS: &[f64] = &[
    0.0001, 0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5,
    5.0, 10.0, 30.0, 300.0,
];

pub(crate) fn memory_observer(
    logger: std::sync::Arc<otto_platform::log::Logger>,
) -> std::sync::Arc<otto_core::agent::memory::MemoryObserver> {
    std::sync::Arc::new(move |stage, outcome, duration| {
        let duration = duration.filter(|_| outcome != MemoryOutcome::Skipped);
        observe_memory(stage, outcome, duration);
        logger.memory_timing(stage_label(stage), outcome_label(outcome), duration);
    })
}

type Series = BTreeMap<(MemoryStage, MemoryOutcome), Sample>;
static SERIES: LazyLock<Mutex<Series>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct Sample {
    operations: u64,
    duration: Option<Histogram>,
}

fn stage_label(stage: MemoryStage) -> &'static str {
    match stage {
        MemoryStage::Recall => "recall",
        MemoryStage::Lifecycle => "lifecycle",
        MemoryStage::Render => "render",
        MemoryStage::Reconcile => "reconcile",
    }
}

fn outcome_label(outcome: MemoryOutcome) -> &'static str {
    match outcome {
        MemoryOutcome::Success => "success",
        MemoryOutcome::Failure => "failure",
        MemoryOutcome::Timeout => "timeout",
        MemoryOutcome::Cancelled => "cancelled",
        MemoryOutcome::Skipped => "skipped",
        MemoryOutcome::Unchanged => "unchanged",
        MemoryOutcome::Written => "written",
    }
}

pub(crate) fn observe_memory(
    stage: MemoryStage,
    outcome: MemoryOutcome,
    elapsed: Option<Duration>,
) {
    let seconds = elapsed.map(|duration| duration.as_secs_f64());

    let mut series = SERIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let sample = series.entry((stage, outcome)).or_default();
    sample.operations += 1;
    if let Some(seconds) = seconds.filter(|_| outcome != MemoryOutcome::Skipped) {
        sample
            .duration
            .get_or_insert_with(|| Histogram::new(BUCKETS))
            .observe(seconds);
    }
}

pub(super) fn render(out: &mut String) {
    let series = SERIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    render_series(out, &series);
}

fn render_series(out: &mut String, series: &Series) {
    let _ = writeln!(
        out,
        "# HELP otto_memory_operations_total Automatic memory operations and skipped recalls.\n# TYPE otto_memory_operations_total counter"
    );
    for (&(stage, outcome), sample) in series {
        let _ = writeln!(
            out,
            "otto_memory_operations_total{{stage=\"{}\",outcome=\"{}\"}} {}",
            stage_label(stage),
            outcome_label(outcome),
            sample.operations
        );
    }
    let _ = writeln!(
        out,
        "# HELP otto_memory_operation_duration_seconds Elapsed time of automatic memory operations.\n# TYPE otto_memory_operation_duration_seconds histogram"
    );
    for (&(stage, outcome), sample) in series {
        let Some(histogram) = &sample.duration else {
            continue;
        };
        let labels = format!(
            "stage=\"{}\",outcome=\"{}\"",
            stage_label(stage),
            outcome_label(outcome)
        );
        let mut cumulative = 0;
        for (upper, bin) in histogram.buckets.iter().zip(&histogram.bin_counts) {
            cumulative += bin;
            let _ = writeln!(
                out,
                "otto_memory_operation_duration_seconds_bucket{{{labels},le=\"{upper}\"}} {cumulative}"
            );
        }
        let _ = writeln!(
            out,
            "otto_memory_operation_duration_seconds_bucket{{{labels},le=\"+Inf\"}} {}",
            histogram.count
        );
        let _ = writeln!(
            out,
            "otto_memory_operation_duration_seconds_sum{{{labels}}} {}",
            histogram.sum
        );
        let _ = writeln!(
            out,
            "otto_memory_operation_duration_seconds_count{{{labels}}} {}",
            histogram.count
        );
    }
}
