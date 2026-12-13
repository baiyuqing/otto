# `otto-transcript-view`

`otto-transcript-view` folds stored session history and live turn events into the transcript a frontend displays. `from_history` renders history messages as [`Item`](src/lib.rs) values and `reduce` folds one [`otto_events::WireEvent`](../events/README.md) into an existing list. Both also take JSON text (`from_history`, `reduce_json`) so provider argument JSON keeps its original key order.

The crate is I/O-free: no clock, filesystem, network, process or environment access. It depends on `otto-core` (message, approval and operation types), `otto-events` (the event it folds), `serde` and `serde_json`.

## Entry points

| Item | Contents |
| --- | --- |
| `Item` | One display entry: user, image, assistant, reasoning, tool call and result, notice and similar kinds. `isError` is camelCase and the other fields are snake_case, a compatibility contract with clients outside this repository |
| `from_history`, `from_history_messages`, `HistoryMessage`, `HistoryBlock` | History messages to display items |
| `reduce`, `reduce_json` | Fold one live event into the item list |
| `phase`, `phase_at`, `status_line` | Turn phase text and the status line |
| `format_args`, `format_args_compact` | Tool-argument formatting that keeps member order and number literals. `format_args` pretty-prints, `format_args_compact` writes one line |
| `INTERRUPTED_OUTPUT_NOTICE` | Text shown for a tool result that an interrupted turn never produced |

## Boundaries

- Dependents: `otto-acp` (ACP updates), `otto-tui` (the attached terminal client and the REPL) and `otto-subagent` (`format_args_compact` renders the arguments of a child's tool calls in `task_steps`). The terminal's own entry model for in-process turns is `otto-tui`'s `tui::entries`, which reads native `Message` and `Event` values instead.
- The crate reads events but does not define them. A change to the serialized event belongs in [`otto-events`](../events/README.md).

## Verification

Run `cargo test -p otto-transcript-view`. `tests/io_boundary.rs` fails on filesystem, process, network, environment, stdio and clock access outside `#[cfg(test)]`. A change to a display item also needs `cargo test -p otto-tui -p otto-acp`.
