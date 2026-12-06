# `otto-terminal` contributor guide

`otto-terminal` implements Otto's terminal frontends: the full-screen TUI, line-oriented REPL, login flows, and REPL slash commands. It presents and routes user interaction; shared runtime/domain behavior remains in `otto`. The crate also supports TUI attach mode through `otto-client`.

## Boundaries

Dependencies are `otto`, `otto-core`, and `otto-client` (plus terminal/rendering libraries). This crate must not depend on `otto-server`, `otto-acp`, or `otto-cli`; the server does not depend on the terminal frontend. The CLI calls public entry points including `tui::run_with_observer_bindings`, `tui::attach`, `cli::repl`, and `cli::login`. Keep internal TUI dependencies flowing through the interaction kernel, feature presenters, and rendering layers as checked by `tests/tui_boundary.rs`. A presenter or command delegates domain behavior to `otto` rather than recreating it.

## Source map and reading path

- [`src/lib.rs`](src/lib.rs) declares the `cli`, `program_resume`, and `tui` frontend modules.
- [`src/cli/`](src/cli/) contains login, REPL, and REPL commands. Start at [`src/cli/repl.rs`](src/cli/repl.rs), then follow prompt/render/command modules and [`src/cli/repl_commands.rs`](src/cli/repl_commands.rs). [`src/cli/wordmark.rs`](src/cli/wordmark.rs) holds the four `otto` wordmark rows shared by the REPL banner and the TUI start screen ([`src/tui/render/startup_logo.rs`](src/tui/render/startup_logo.rs)).
- [`src/tui/mod.rs`](src/tui/mod.rs) owns the full-screen event and terminal lifecycle. [`src/tui/app.rs`](src/tui/app.rs) handles interaction state, including the phases of a queued input in [`src/tui/app/pinned_input.rs`](src/tui/app/pinned_input.rs); [`src/tui/backend.rs`](src/tui/backend.rs) selects local or attached behavior; [`src/tui/features/`](src/tui/features/) contains feature presenters; [`src/tui/render.rs`](src/tui/render.rs) lays out each frame and draws the Chat screen through the ratatui widgets in [`src/tui/render/`](src/tui/render/) (transcript, composer, pinned queued inputs above the composer, suggestions, task panel, footer); each widget holds the values it reads as fields, and a `StatefulWidget` returns what the renderer computes (caret position, transcript scroll bounds). [`src/tui/transcript.rs`](src/tui/transcript.rs) formats transcript rows; [`src/tui/transcript/tool_content.rs`](src/tui/transcript/tool_content.rs) and [`diff_rows.rs`](src/tui/transcript/diff_rows.rs) build the default view of a tool call (header argument, capped result rows, numbered diff), and [`blocks.rs`](src/tui/transcript/blocks.rs) decides which entries produce rows and where blank separators go, for both the renderer and the render cache.
- [`src/tui/attach.rs`](src/tui/attach.rs) and [`src/tui/attach/`](src/tui/attach/) implement attached transport and event handling.
- Unit tests are colocated with modules. The CLI integration tests [`tui_pty.rs`](../otto-cli/tests/tui_pty.rs) and [`tui_attach_pty.rs`](../otto-cli/tests/tui_attach_pty.rs) cover real terminal interaction.

For a user action, trace terminal input → interaction/app state → backend or `otto` controller → events/state → presenter/rendering. For attach mode, follow the backend into the attach transport and then back into the same UI interaction/render path.

## Workspace memory

In the local TUI, `/memory workspace` opens project inventory and its comparison
with the most recent sent request for this session. Press `v` to switch views,
`n` for the next inventory page, `r` to refresh, or `c` to inspect repository
instructions via `/context`. Select a project record and press Enter to verify
and reveal its current revision. In the sent-request view, `q` reveals the
recall input when available; that input does not prove keyword matching.
Escape closes a disclosure. The command is read-only and unavailable in
attach mode and the line REPL. Recent send evidence is not restored on restart.

## Session Inspector

F5 opens/closes the read-only Session Inspector from Chat without touching the
composer draft or images. Tab and Shift+Tab switch Context/Timeline; arrows
select, Enter expands a section or opens a scrollable detail document, and Esc
returns. F5 also closes nested inspector details, but never covers an existing
modal or observer. `/help` includes these bindings; `/context` remains unchanged.

[`features/inspector.rs`](src/tui/features/inspector.rs) reuses the Context
presenter's report, basis, search, order and excluded-item behavior. Its segmented
bar shows selected-basis section estimates, not provider usage or capacity.
[`render/inspector_view.rs`](src/tui/render/inspector_view.rs) adds foreground-only
selection, tabs, and a split detail preview at 100 inner columns; narrower views
use Enter drilldown. Timeline is rebuilt from the current TUI transcript, grouping
entries by user turn and showing tools/results; it is not a historical provider
request archive. Folded tool results are adjacent to their call, not independently
timestamped events. Reopen to fetch a fresh Context report; Timeline updates live.
No new runtime configuration, dependencies, persistence format or backend API.

## Verification

Run `cargo test -p otto-terminal` for the crate, including its boundary test. The terminal PTY integration tests are owned by `otto-cli`: run `cargo test -p otto-cli --test tui_pty`, `cargo test -p otto-cli --test tui_attach_pty`, or `make test-tui` for both PTY targets. Use the focused test module nearest a changed interaction, presenter, or renderer before broader verification.

When changing frontend behavior, update this guide and affected canonical docs, tests, schemas, and model-callable capability descriptions in the same PR. Keep entry-point and dependency boundaries consistent with the manifest and boundary tests.
