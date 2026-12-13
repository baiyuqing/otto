# `otto-compaction`

`otto-compaction` chooses which history to compact, builds and validates the summary request, and defines the checkpoint block format. It holds the functions of a compaction that read no agent state. The orchestration around them (hooks, turn budget, provider calls, session writes, remote compaction) stays in [`otto-agent`](../agent/README.md).

The crate is I/O-free: no clock, filesystem, network, process or environment access. It depends on `otto-core` (messages, `Request`, `AgentError`, the `RequestSizer` port), `otto-transcript` (checkpoint, details and citation records), `otto-redact` (the `Redactor` that filters cited claims), `otto-context-estimate` (token estimates), `serde` and `serde_json`. It never depends on `otto-agent`.

## Modules

| Module | Contents |
| --- | --- |
| `compaction_select` | `select_compaction`: the safe prefix to summarize, the messages to keep and the first kept entry |
| `summary` | `SUMMARIZATION_SYSTEM_PROMPT`, `build_summary_request`, `build_cited_summary_request`, the summary input serialization and the byte bounds |
| `summary_validate` | `REQUIRED_SUMMARY_HEADINGS`, validation of a structured and a turn-prefix summary, `combine_summary` |
| `summary_details` | The checkpoint blocks appended to a summary (carried user messages, capability updates, plan, file details, claims) and their removal |
| `citations` | Splitting the `OTTO_SOURCE_CLAIMS` trailer from a summary and merging validated claims |
| `memory_references` | `summarized_memory_references`: the memory record references a checkpoint carries |
| `response` | `validate_provider_response_message`, `validate_raw_summary_response_bound` |
| `budget` | `CompactionRequestSettings`, `compaction_retained_budget`, `estimate_compacted_context`, `saturating_token_add` |

`CompactionRequestSettings` borrows the fields of the agent `Options` that these functions read: the model, system prompt, thinking and cache key of the request, the request sizer, `hard_input_window` and `reserve_tokens`. `otto-agent` builds it from its `Options`.

## Boundaries

- The summary prompt text, the required headings, the checkpoint block format and the claims trailer are compatibility contracts with persisted checkpoints. Change them only on purpose, and document the change.
- Dependent: `otto-agent`. The tests of `otto-controller` (`summary_details`) and `otto-http-server` (`summary_validate`) use it as a dev-dependency.
- Event and result types (`CompactionPlan`, `CompactionResult`, `CompactionSettings`) stay in `otto-agent`.

## Verification

Run `cargo test -p otto-compaction`. `tests/io_boundary.rs` fails on filesystem, process, network, environment, stdio and clock access outside `#[cfg(test)]`. A change to the summary request or the checkpoint blocks also needs `cargo test -p otto-agent`.
