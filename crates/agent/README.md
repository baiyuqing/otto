# otto-agent

`otto-agent` is Otto's agent loop: one user message, then provider calls alternating with tool calls until the model stops asking for tools. It wraps the loop in proactive and overflow-triggered compaction, memory recall, inbox notifications, the secret redactor and the tool-result overlay. It uses no filesystem, network, process, environment or wall-clock API. The caller supplies the clock, the identifier generator, the provider transport, the tool executor and the session store through the `Provider`, `ToolExecutor` and `Session` ports of [`otto-core`](../core/README.md).

The crate depends on `otto-core`, `otto-redact` (the `Redactor` and the tool-argument placeholder check), `otto-transcript` (the `Session` port and the `otto.*` records), `otto-turn-limits` (the budget and the progress guard), `otto-compaction` (history selection, summary request and validation) and `otto-context-estimate` (token estimates). The native implementations of the ports live in [`crates/application`](../application/README.md) and the crates above it.

## Modules

| Module | Contents |
| --- | --- |
| `lib.rs` | `Agent<P, T, S>`, `Options`, `Agent::run`, `INIT_PROMPT` |
| `events` | `Event`, `EventSink`, the compaction and API-status vocabulary |
| `turn_run`, `provider_step`, `provider_call`, `provider_request`, `provider_hooks`, `tool_dispatch`, `step_control`, `attempt_failure` | One turn: provider calls, tool dispatch, retries and step interrupts |
| `compaction` (with `compaction/summary_requests`, `compaction/remote`, `compaction/retractions`), `overflow`, `context_cost`, `context_exclusion`, `context_report` | The compaction orchestration (hooks, turn budget, provider calls, session writes, remote compaction) and overflow handling |
| `memory`, `memory_step`, `memory_retraction`, `memory_message_evidence` | Memory recall, observation and retraction notices |
| `steering`, `goals`, `hooks`, `oneshot`, `capabilities`, `image_input`, `sent_request`, `tool_result_usage` | Mid-turn guidance, goal handling, hook ports and one-shot requests |
| `run_tests`, `tests` | Loop tests that drive an `Agent` with scripted providers, tools and sessions |

The `Session` port and its records are in [`otto-transcript`](../transcript/README.md). Values the loop shares with the session, config and mailbox contracts are in `otto-core` instead: `agent_error::AgentError`, the `Exceeded` and `Stall` outcomes, `inbox` and the other contracts. The selection of the history to compact, the summary request and its validation, and the checkpoint block format are in [`otto-compaction`](../compaction/README.md), and the token estimates are in [`otto-context-estimate`](../context-estimate/README.md). The budget accounting and the progress guard are in [`otto-turn-limits`](../turn-limits/README.md). The `Redactor` is in [`otto-redact`](../redact/README.md).

## Example

`examples/scripted_agent.rs` runs one agent turn offline with a scripted `Provider`, a `ToolExecutor` and a `MemorySession`.

```sh
cargo run -p otto-agent --example scripted_agent
```

## Reading and changing a flow

Start at `src/lib.rs`, then follow `turn_run.rs` into `provider_step.rs` and `tool_dispatch.rs`. A change to a port contract belongs in `otto-core` and updates its implementations in `otto-application` in the same change. Update this README in the same PR whenever a change alters the responsibilities, paths or dependencies described here.

## Verification

Run `cargo test -p otto-agent`. `tests/io_boundary.rs` fails on filesystem, process, network, environment, stdio and clock access outside `#[cfg(test)]`. `tests/memory_retraction_boundary.rs` fails when the retraction notice code reads record text, a candidate reason or a model explanation. `run_tests/claude_cache_prefix.rs` encodes the requests of consecutive turns with the Claude codec of `otto-provider` (`codec::claude`) and is the only reference from this crate to a provider codec. It is test code, and `otto-provider` is a dev-dependency of this crate.
