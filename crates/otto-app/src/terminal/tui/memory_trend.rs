//! Numeric, process-local diagnostics; never stores transcript text or identifiers.
use std::{collections::VecDeque, io::Write, time::Instant};

use otto_application::app::Controller;
use serde::Serialize;

pub(super) const CAPACITY: usize = 128;

#[derive(Serialize)]
struct Sample {
    completed_turn: u64,
    elapsed_ms: u64,
    rss_bytes: Option<u64>,
    history_entries: usize,
    outstanding_subagent_tasks: Option<usize>,
}

pub(super) struct MemoryTrend {
    started: Instant,
    completed: u64,
    samples: VecDeque<Sample>,
    // Keep the export private and alive until replaced or the TUI exits.
    export: Option<tempfile::NamedTempFile>,
}

impl Default for MemoryTrend {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            completed: 0,
            samples: VecDeque::with_capacity(CAPACITY),
            export: None,
        }
    }
}

impl MemoryTrend {
    pub(super) fn record(&mut self, controller: &Controller, history_entries: usize) {
        let outstanding = controller.tasks().map(|tasks| {
            tasks
                .list()
                .iter()
                .filter(|task| !task.status.final_status())
                .count()
        });
        self.push(rss_bytes(), history_entries, outstanding);
    }

    fn push(&mut self, rss_bytes: Option<u64>, history_entries: usize, outstanding: Option<usize>) {
        self.completed += 1;
        if self.samples.len() == CAPACITY {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            completed_turn: self.completed,
            elapsed_ms: self
                .started
                .elapsed()
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX),
            rss_bytes,
            history_entries,
            outstanding_subagent_tasks: outstanding,
        });
    }

    fn json(&self) -> Result<String, String> {
        #[derive(Serialize)]
        struct Snapshot<'a> {
            schema_version: u32,
            scope: &'static str,
            capacity: usize,
            completed_turns: u64,
            samples: &'a VecDeque<Sample>,
        }
        serde_json::to_string_pretty(&Snapshot {
            schema_version: 1,
            scope: "local_tui_process",
            capacity: CAPACITY,
            completed_turns: self.completed,
            samples: &self.samples,
        })
        .map_err(|_| "Could not encode memory trend JSON; retry /memory-trend json".into())
    }

    pub(super) fn display(&mut self, args: &str) -> Result<String, String> {
        if args == "json" {
            let json = self.json()?;
            let mut file = tempfile::Builder::new()
                .prefix("otto-memory-trend-")
                .suffix(".json")
                .tempfile()
                .map_err(|_| {
                    "Could not create private export; check your temporary directory and retry"
                        .to_string()
                })?;
            file.write_all(json.as_bytes())
                .and_then(|_| file.flush())
                .map_err(|_| {
                    "Could not write export; check temporary disk space and retry".to_string()
                })?;
            let text = format!(
                "Memory trend JSON (schema 1) exported to:\n{}\n\nRead/copy this file before exporting again or exiting Otto. No transcript text is included.",
                file.path().display()
            );
            self.export = Some(file);
            return Ok(text);
        }
        if !args.is_empty() {
            return Err("Usage: /memory-trend [json] (no output paths accepted)".into());
        }
        let mut text = format!(
            concat!(
                "Local TUI memory trend: {} / {} retained samples; {} completed turns\n",
                "RSS: whole process bytes; history: cached TUI entries, NOT heap bytes.\n",
                "Outstanding: queued/running sub-agent tasks only; n/a means unavailable.\n",
                "No leak diagnosis. /memory-trend json exports a private JSON file.\n\n",
                "turn | elapsed ms | RSS bytes | history entries | outstanding sub-agent tasks\n"
            ),
            self.samples.len(),
            CAPACITY,
            self.completed
        );
        for sample in &self.samples {
            let rss = sample
                .rss_bytes
                .map_or_else(|| "n/a".into(), |n| n.to_string());
            let outstanding = sample
                .outstanding_subagent_tasks
                .map_or_else(|| "n/a".into(), |n| n.to_string());
            text.push_str(&format!(
                "{} | {} | {rss} | {} | {outstanding}\n",
                sample.completed_turn, sample.elapsed_ms, sample.history_entries
            ));
        }
        if self.samples.is_empty() {
            text.push_str("No completed turns yet. Run a local turn, then reopen /memory-trend.\n");
        }
        Ok(text)
    }
}

// Audited FFI boundary, matching other terminal platform integrations. libc's
// current-task accessor is deprecated in favor of a new dependency we do not need.
#[allow(unsafe_code, deprecated)]
fn rss_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::mach_task_basic_info>::zeroed();
        let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
        // SAFETY: task_info receives a correctly sized, aligned output buffer and
        // count for this flavor, and only queries the current process's task port.
        let result = unsafe {
            libc::task_info(
                libc::mach_task_self(),
                libc::MACH_TASK_BASIC_INFO,
                info.as_mut_ptr().cast(),
                &mut count,
            )
        };
        if result != libc::KERN_SUCCESS || count != libc::MACH_TASK_BASIC_INFO_COUNT {
            return None;
        }
        // SAFETY: a successful task_info call initialized the whole structure.
        Some(unsafe { info.assume_init() }.resident_size)
    }
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let rss = status
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))?;
        let mut fields = rss.split_whitespace();
        let kib = fields.next()?.parse::<u64>().ok()?;
        (fields.next()? == "kB").then_some(())?;
        kib.checked_mul(1024)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    None
}

#[cfg(test)]
#[path = "memory_trend_tests.rs"]
mod tests;
