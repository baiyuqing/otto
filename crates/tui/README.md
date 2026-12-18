# `otto-tui`

`otto-tui` is the terminal user interface (full-screen TUI and line REPL) for an Otto session. The full-screen TUI runs a local session or attaches to `otto serve`. The line REPL, its slash commands and the login flows share the same session controller from `otto-controller`. It presents and routes user interaction, while shared runtime and domain behavior stays in `otto-assembly` and `otto-controller`. Process startup, flag parsing and subcommand dispatch stay in `otto-cli`, which depends on this crate.

The transcript renders Markdown with styled headings, indented nested lists,
vertical quote bars, and code blocks with a dimmed language label row.
Code indentation and empty source lines are preserved; inline code has a distinct
background. Tables use box-drawing borders, bold headers and terminal display
width for CJK column alignment. The pinned `tui-markdown` renderer receives the
viewport width minus the transcript gutter to lay out tables; minimum-width
tables still wrap with the transcript. Code blocks have no fence rows: a fenced block with a language
starts with a dimmed label row, and every code row is indented by two columns
and wraps at any display column without dropping characters. Inside a
blockquote, code rows carry the same `│` quote bar as quoted text. Code uses a single
text color, not syntax highlighting. A thin adapter escapes decoded
parser events before layout and checks final spans, preserves literal CJK strong
delimiters inside links/images/tables/code, and owns output for the width-keyed
transcript cache. No parallel general-purpose Markdown renderer is retained.

Popup choice lists and vertical action menus wrap on Up/Down at either end;
disabled actions are skipped. Page navigation still stops at list boundaries,
and document scrolling and composer history do not wrap.

Automatic `auto-mode` grants do not produce transcript cards or reset its scroll
position. Records remain available for explicit inspection; failed or unknown
application status is still shown, as are approvals needing human action.

## Boundaries

- Dependencies: `otto-controller` (the session controller and fixtures), `otto-assembly` (runtime and fixtures), `otto-http-client` (`--attach`), `otto-core`, `otto-transcript`, `otto-agent`, `otto-events`, `otto-transcript-view`, `otto-config`, `otto-config-store`, `otto-session`, `otto-sandbox`, `otto-subagent`, `otto-approval`, `otto-auth`, `otto-mcp`, `otto-schedule`, `otto-shell-tool`, `otto-fs`, `otto-log` and the terminal libraries `ratatui`, `crossterm`, `unicode-width`, `pulldown-cmark`, `tui-markdown` and `image`. Never depend on `otto-cli`. No other crate imports it except `otto-cli`.
- Keep the internal TUI dependencies flowing through the interaction kernel, the feature presenters and rendering, as [`tests/tui_boundary.rs`](tests/tui_boundary.rs) checks.
- Attach mode (`--attach`) goes through `otto-http-client`. The wire protocol, key bindings, REPL commands and terminal escape output are contracts that snapshot and rendering tests pin.

## Source map and reading path

- [`src/lib.rs`](src/lib.rs) declares the modules `cli`, `osc7501`, `osc7577`, `program_resume` and `tui`. `osc7501` and `osc7577` encode the OSC 7501 program status and the OSC 7577 program resume reports. `program_resume` is the frontend's use of the latter.
- [`src/cli/`](src/cli/) holds the line REPL and the login flows. Start at [`src/cli/repl.rs`](src/cli/repl.rs), then follow the prompt, render and command modules and [`src/cli/repl_commands.rs`](src/cli/repl_commands.rs). [`src/cli/login.rs`](src/cli/login.rs) runs `otto login` and `otto logout`. [`src/cli/wordmark.rs`](src/cli/wordmark.rs) holds the four `otto` wordmark rows shared by the REPL banner and the TUI start screen ([`src/tui/render/startup_logo.rs`](src/tui/render/startup_logo.rs)).
- [`src/tui/mod.rs`](src/tui/mod.rs) owns the full-screen event and terminal lifecycle. [`src/tui/app.rs`](src/tui/app.rs) handles interaction state, including the phases of a queued input in [`src/tui/app/pinned_input.rs`](src/tui/app/pinned_input.rs). [`src/tui/backend.rs`](src/tui/backend.rs) selects local or attached behavior. [`src/tui/features/`](src/tui/features/) contains the feature presenters. [`src/tui/render.rs`](src/tui/render.rs) lays out each frame and draws the Chat screen through the ratatui widgets in [`src/tui/render/`](src/tui/render/) (transcript, composer, pinned queued inputs above the composer, suggestions, task panel, footer). Each widget holds the values it reads as fields, and a `StatefulWidget` returns what the renderer computes (caret position, transcript scroll bounds). [`src/tui/transcript.rs`](src/tui/transcript.rs) formats transcript rows. [`src/tui/transcript/tool_content.rs`](src/tui/transcript/tool_content.rs) and [`diff_rows.rs`](src/tui/transcript/diff_rows.rs) build the default view of a tool call (header argument, capped result rows, numbered diff), and [`blocks.rs`](src/tui/transcript/blocks.rs) decides which entries produce rows and where blank separators go, for both the renderer and the render cache.
- [`src/tui/attach.rs`](src/tui/attach.rs) and [`src/tui/attach/`](src/tui/attach/) implement the attached transport and event handling.

The entry points `otto-cli` calls are `otto_tui::tui::run_with_observer_bindings`, `otto_tui::tui::attach::run_with_observer_bindings`, `otto_tui::cli::repl::Repl`, `otto_tui::cli::login::run_auth_command` and `browser_opener`, `otto_tui::program_resume` and `otto_tui::osc7577`, and `otto_tui::tui::reset_terminal_input_modes_after_panic`.

For a user action in the terminal, trace terminal input, interaction and app state, backend or `otto-controller` controller, events and state, then presenter and rendering. For attach mode, follow the backend into the attach transport and then back into the same UI interaction and render path.

## Context inspection

`/context` presents an expandable request-composition hierarchy with explicit
expand/detail actions, explanatory leaf documents, and estimated totals outside
selectable rows. Excluded history is separate from request totals. Search and
request-order views use the same selected request basis. The canonical behavior
and keys are documented in [slash commands](../../docs/manual/slash-commands.md).

F5 opens and closes the read-only Session Inspector from Chat without touching the composer draft or images. Tab and Shift+Tab switch Context and Timeline, arrows select, Enter expands a section or opens a scrollable detail document, and Esc returns. F5 also closes nested inspector details, but never covers an existing modal or observer. `/help` includes these bindings, and `/context` remains unchanged.

[`src/tui/features/inspector.rs`](src/tui/features/inspector.rs) retains the Context presenter's original section-list projection, cost-summary rows and raw previews, sharing its report, basis, search, order and excluded-item behavior. Its segmented bar shows selected-basis section estimates, not provider usage or capacity. [`src/tui/render/inspector_view.rs`](src/tui/render/inspector_view.rs) adds foreground-only selection, tabs and a split detail preview at 100 inner columns, and narrower views use Enter drilldown. Timeline is rebuilt from the current TUI transcript, grouping entries by user turn and showing tools and results. It is not a historical provider request archive. Folded tool results are adjacent to their call, not independently timestamped events. Reopen to fetch a fresh Context report, and Timeline updates live. The inspector adds no runtime configuration, dependencies, persistence format or backend API.

## Verification

Run `cargo test -p otto-tui --all-features` for this crate. `cargo test -p otto-tui --test tui_boundary` checks the dependency boundary, and `cargo test -p otto-tui --lib tui::` runs the TUI unit tests. Real-terminal coverage drives the `otto` binary and is in `otto-cli`: `cargo test -p otto-cli --test tui_pty` and `cargo test -p otto-cli --test tui_attach_pty`, or `make test-tui` for both.

When changing terminal behavior, update this guide and any affected canonical docs, schemas and tests in the same PR.
