# Interactive use

Previous: [Getting started](getting-started.md) · [Documentation index](../README.md) · Next: [Safety and tools](safety-and-tools.md)

## Local memory trend

In the local full-screen TUI (`otto --ui tui`), `/memory-trend` shows the
newest 128 completed-turn samples, including failed/canceled turns that return
to the TUI, compactions and sub-agent wake turns. `/help` and slash completion
list the command. It is not available with `--attach`, the line REPL, or HTTP.
There is no listener, background sampler or scheduling change.

Each sample contains elapsed milliseconds since TUI startup, process RSS in
bytes, cached TUI history size in **entries** (not messages, tokens or heap
bytes), and queued or running sub-agent task count when a registry is available. Unavailable RSS
or task counts are `n/a` in the display and `null` in JSON. RSS covers the whole
Otto process, not just the current session; other outstanding work is not counted.
History counts the visible cached transcript entries, including system/tool entries,
and can shrink after compaction or a session switch. Samples
span session switches in the same TUI without recording session identifiers.
They reset when Otto restarts; this is a trend, not a leak diagnosis.

Use `/memory-trend json` to export the retained snapshot as a readable, private
(owner-only on Unix) temporary `.json` file. The TUI shows its exact path; read
or copy it **before the next export or exiting Otto**, which removes the file.
For example, in another terminal, run `jq . '<path shown by Otto>'` or
`cp '<path shown by Otto>' ./memory-trend.json`. No arbitrary export paths are
accepted. If creation/writing fails, check temporary-directory permissions or
disk space and retry. No configuration or credentials are needed.

JSON schema version 1 contains `schema_version`, `scope` (`local_tui_process`),
`capacity` (128), `completed_turns`, and oldest-first `samples`. Each sample has
`completed_turn`, `elapsed_ms`, nullable `rss_bytes`, `history_entries`, and
nullable `outstanding_subagent_tasks`. Exported data contains no transcript
text, prompts, tool output, session/workspace IDs, or paths. Before any completed
turn it is a valid snapshot with an empty `samples` array. Consumers should
check `schema_version` before interpreting fields. Reopen the command to refresh
its static snapshot. Upgrade using the normal source-install/restart procedure;
no migration or persistent trend state is involved.

## Rex terminal status

The local TUI and `otto --attach` report their current state using the generic
[Program Status Protocol (OSC 7501)](https://www.superlogical.com/rex/docs/build/program-status).
Rex and [Herdr App / Core](#herdr-app--core) can use it to indicate work in
progress, pending permission, completion or failure. Status reporting does not
add an approval channel: review and decide requests through Otto's existing
approval UI.

Status reporting is enabled by default in interactive TUI terminals and needs
no plugin, API credential or additional sandbox permission. Terminals that do
not support the protocol can ignore it. Reports contain only fixed state fields
and `app=otto`, not prompts, tool arguments, approval text or credentials. They are
terminal control sequences, not conversation messages or server API events.

To use it after upgrading, rebuild/install Otto using the
[installation and upgrade instructions](../../README.md#install-from-source),
then restart the terminal client, including an attached client. Existing
processes do not acquire the new reporter without a restart. This integration
does not cover the line REPL, headless runs, HTTP clients or ACP clients.

If no status appears, check that the rebuilt TUI client is running in a terminal
that supports OSC 7501 and that any terminal multiplexer forwards the sequence.
Status presentation is controlled by the terminal; ordinary TUI operation and
approval remain available without it. No extra permissions or relaxed sandbox
settings are needed to recover.

## Rex tab title

In an interactive Rex terminal, the local TUI and `otto --attach` temporarily
set the current terminal pane's title to `Otto`. Otto saves the title each time
it takes the foreground, including after a suspend. On exit or suspend, it
restores the title saved for that foreground period.
It does not rename the Rex tab or session. A forced kill may skip cleanup.

This is automatic when Rex provides the current session and pane IDs and `rex`
is on the terminal client's `PATH`. Otto reads the previous title from Rex with
a short timeout; if it cannot read it, it leaves the title alone. Rebuild or
upgrade Otto, then restart the terminal client to pick up the change. If the
name still does not appear, check Rex's **Settings → Terminal → Titles → Prefer
generated titles** and any manually assigned tab name, which can take precedence.

## Copy session details

`/session` opens the current session's details with **Copy Session ID** selected
by default. Use Up/Down to select **Copy all displayed details**, Enter to copy,
and Esc to close. Copying leaves the popup open with success or failure feedback;
Ctrl-C keeps its existing behavior. A failed copy can be retried after fixing the
terminal host's clipboard helper (`pbcopy` on macOS, or `wl-copy`, `xclip` or `xsel`
on Linux). In `--attach` mode, copying runs on the terminal client, not the server.
No OSC 52 fallback is used. Restart the rebuilt/reinstalled terminal client to use
the updated popup.

## Local input IDs and recovery

When the local TUI accepts a natural-language submission, it saves it before
clearing the composer. **After the local save succeeds, the submitted body
appears in the transcript immediately**, with its stable input ID and current
status; no slash command is needed to see it. If the session write fails, the
draft remains in the editor and the TUI reports the error; nothing is sent. Fix
the reported storage or permission problem and submit again.

Press Enter to submit directly when idle. While a turn is busy, Enter queues the
submission as the next turn; it does not steer the active turn. Ctrl+Enter
requests interruption and prioritizes that prompt next, but works only when the
terminal reports Ctrl+Enter distinctly. If it sends plain Enter instead, the
ordinary Enter behavior applies. Interruption does not roll back work already
performed. Ordinary queued messages run in submission order; sending another
message does not replace an earlier one.
No flag or new permission is required: rebuild/reinstall with `make install`,
stop the old process, and restart `otto` normally.

Every submission gets a distinct stable input ID, even when its text is identical
to an earlier input. Status notices show `[ID] source / delivery / status`; use
`/inputs` when you need to look up an input by ID. The composer banner identifies
the next queued input. Press Ctrl+U to withdraw that input without changing the
current draft. With nothing queued, Ctrl+U clears the draft. Once an input
leaves the queue, Ctrl+U cannot recall it:

- `pending`: a recoverable intent was saved, not proof of admission or execution.
- `accepted`: handed to the current task or a prompt action, not proof of effects.
- `delivered`: the canonical session contains the user message with that ID. This
  means model-context delivery, **not** successful completion of requested work.
- `rejected`, `failed`, `withdrawn`, or `uncertain`: inspect the ID and any effects
  before retrying. A crash can leave `pending` or `accepted` even if work began.

Delivery metadata uses `direct`, `queued`, and `steering` values. In the local
TUI, an idle Enter submission is direct (`direct`); an Enter submission during a
busy turn waits as the next turn (`queued`). These values describe delivery,
separately from source and lifecycle status. Ctrl+Enter interruption is subject
to terminal modified-key support, and does not undo completed work. Withdrawal
is available only through the inline affordance while the input can actually be
withdrawn; there is no withdrawal slash command.


After a crash or restart:

1. Open the original workspace and resume the original session (`/resume`).
2. Run `/inputs` in the main composer. It lists full IDs, source, delivery, and
   current evidence in that session/workspace. The TUI summarizes inputs whose
   delivery remains unconfirmed; it does not announce historical `delivered`
   inputs on resume.
3. Run `/recover <full-id>` to restore its saved text **as a draft only**. Check
   history and external effects before sending it again. Enter creates a new ID.

Unresolved local intents and locally journaled active-turn guidance are never
replayed automatically on restart. Recovery is not an execution retry. The
records are append-only native session custom events, outside model history,
and receive the normal credential sanitization; a recovered draft can therefore
contain redactions. Session switches do not move a pending input to another
session. Forks do not adopt the original session's recoverable intents.
`--no-session` keeps the same identity/status behavior in memory only: closing the
process loses those records and drafts, and there is no restart recovery.

User-message rows also display their stable ID and persisted origin when known.
Confirmed human ingress sources are local `tui`, `repl`, `one_shot`, `http`, and
`acp`; attached TUI and connector application names are unverified `client_source`
claims under the observed HTTP/ACP transport, never promoted to confirmed source.
Legacy origin/identity stays `unknown`. Runtime notifications and generated
approval-dialogue answers remain context, not newly attributed human input.
Restricted approval dialogues preserve the actual human ID/provenance separately
from generated context. The local pre-clear recovery journal does not apply to
external ACP/HTTP editors; see [servers and connectors](servers-and-connectors.md)
for their admission/queue semantics and client-visible receipts.

## Frontends

Selection:

- `auto` starts the interactive TUI only when **both** stdin and stdout are
  terminals. It falls back to the REPL for piped input, redirected output, and
  other non-TTY runs.
- `tui` forces the TUI and fails fast if stdin or stdout is not a terminal.
- `repl` forces the line-oriented REPL even from an interactive terminal.

```bash
otto --ui auto
otto --ui tui
otto --ui repl
OTTO_UI=repl otto
```

When stdin and stdout are terminals, the local REPL, one-shot prompt, TUI and
`--attach` TUI report Otto's root lifecycle through the terminal-native
[OSC 7501 Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status).
A supporting terminal can use these reports for tab indicators, notifications
or an agent inbox:

- before work starts, or after a canceled turn, the state is `idle`;
- an active turn is `working`;
- a pending human approval is `blocked` with `kind=permission`;
- a successful turn is `done`, and a failed turn is `error`.

`done` is intentionally retained while Otto waits for the next input, so a
supporting terminal can keep an unseen result in its inbox. Starting another
turn replaces it with `working`.

Reports use `app=otto` and fixed, non-sensitive messages; prompts, commands,
approval details and model output are never included. Otto sends reports
without a feature-detection query because terminals are required to ignore
unknown OSC sequences. Redirected and piped output receives no status escape
sequences. This integration currently reports only the root Otto process: it
does not report per-sub-agent records, progress percentages or a terminfo
capability.

### TUI behavior

- Feature panels open over the conversation. `Tab`/`Shift+Tab` change focus,
  arrows navigate, Enter activates, and Esc returns/dismisses without deciding.
  Returning from details restores selection/draft; queries do not block input.
- Approval panels select **Approve/Accept** on the left by default; use
  `←`/`→` and Enter to approve or deny. The read-only document does not take
  focus, but arrows/Page keys scroll it. There is no feedback field. Successful
  decisions close the panel and advance to the next request in creation order;
  errors keep it open. Esc leaves a request pending; `/approve` reopens it.
- Live approval notices in local and attached TUI sessions show labeled title,
  state, application status, reason/feedback and request details, omitting empty
  fields. Updates replace the same approval's display instead of repeating the
  request. Commands and code remain literal, with multiline JSON request values
  decoded once; terminal control sequences remain visibly escaped. This is enabled
  by default, with no extra configuration or permissions. Same-session history
  refreshes retain notices observed by this TUI, but restarting/resuming a session
  does not reconstruct structured notices from stored messages; approval discovery
  and decisions are unchanged.
- Runs in the terminal's alternate screen. Use the TUI's transcript scrolling
  to review earlier rows; the normal terminal scrollback is not the transcript.
- Transcript markers distinguish submitted prompts (`❯`), replies/tool calls
  (`⏺`), indented results (`⎿`) and system notices/checkpoints (`✻`). Failed
  tools are red; prompts are shaded.
- While a turn is running, an animated status line is shown under the
  transcript, and the composer title reads `Working — Enter queues for this
  turn · Esc cancels turn`. Once input is queued, a yellow `◆ QUEUED …` banner
  on a shaded background stays pinned immediately above the composer, even
  while the transcript scrolls. All accepted pending guidance also appears in
  the main conversation as temporary `[Queued for current turn]` user rows;
  queued-next input uses `[Queued next input]`. These rows are not written to
  history: delivery replaces a pending row with the actual user message rather
  than duplicating it, and withdrawal removes it. Session switching and attached reconnect reload the current turn's pending
  guidance; after process loss, locally journaled input requires explicit recovery
  by ID rather than automatic replay. A local queued-next input stays scoped to
  its original session. Local and attached
  terminals periodically refresh current-session guidance, including full text
  submitted by other clients. A delivered pending row remains visible until its
  actual user-message row arrives. Sending your own text returns the transcript
  to follow-bottom. Other clients' messages do not move a scrolled historical
  viewport: `NEW MESSAGES BELOW` above the composer offers `Ctrl+End` to jump
  to the bottom (with no feature screen open). Ordinary guidance uses
  `◆ QUEUED FOR CURRENT TURN` and changes the title to `Queued for current turn · Ctrl+U recall to
  edit · Esc delivers now`. `Ctrl+U` waits for the runtime to confirm that the
  guidance was not delivered, then returns its exact text to an empty composer
  for editing; a draft typed while recall is pending is never overwritten. A
  queued slash command uses `◆ QUEUED NEXT INPUT` and the
  title `Queued next input · Ctrl+U withdraw`, because it remains local until
  the active turn succeeds. Ordinary input is
  delivered within the same turn after the current provider response or tool
  call finishes. `Esc` while guidance is queued delivers it sooner: the
  running provider response or tool call is stopped, every queued message is
  appended, and the same turn continues with the next model call. A stopped
  tool call is recorded as `cancelled`; the tool calls after it in the same
  response are not started. Reply text streamed by a stopped model call stays
  on screen but is not saved in history, and the transcript shows `Step
  interrupted; delivering N queued message(s).` While an approval is pending,
  `Esc` does neither; the transcript names `Ctrl+C`, which cancels the turn.
  Sub-agent delegation never adds a blocking wait tool; child
  results arrive through a runtime-owned wake turn. Slash commands still wait
  until the turn finishes. If the turn ends before that delivery — `Ctrl+C`,
  `Esc` with nothing queued, a provider failure, or the turn deadline — the
  guidance is not delivered and Otto says so, quoting the message; when the
  composer was empty, the text is put back there to send again. The status
  line reads
  an animated spinner and the current phase, without thinking/reasoning or
  total-turn duration. The phase is `waiting for model`,
  `reasoning`, `responding`, `compacting`, or `running TOOL` (raw arguments
  stay in the expanded record). During a provider transport retry — a ChatGPT
  retry, or an OpenAI-compatible one whose reason is `connection failed`,
  `connection interrupted`, `model output idle timeout`, `HTTP 429` or
  `HTTP 503` — it shows
  `retry A/M after REASON, waiting Ns`, with a live countdown, followed by
  `requesting` once the delay ends. `A/M` counts retries (1/3 through 3/3);
  the retry countdown keeps updating. Esc or Ctrl+C cancels the retry,
  including its wait. This countdown is a retry delay, not reasoning duration.
- When a thinking effort is set and the provider returns reasoning summaries,
  the summary text streams as a dimmed `reasoning` entry before the reply and
  is saved in the session, so a resumed session shows it again.
- While idle, a pending notification — a finished sub-agent, or a `remind`
  timer — starts a wake turn that delivers it and lets the model continue.
- A due [`schedule`](safety-and-tools.md#schedule) item created from a terminal is shown as a
  system line and rings the terminal bell. When several TUIs or REPLs run on
  the host, including `otto --attach`, one of them shows each item. The REPL
  prints it as a line while it waits for input.
  Esc cancels it the same way as a user turn. Composer text is left in place.
- Assistant responses render as Markdown; if rendering fails, Otto falls back
  to escaped plain text.
- Tool calls default to the action/tool name, a known target (when available),
  explicit `running` / `completed` / `error` / `cancelled` status, and a bounded
  key result. Locally observed executions show live elapsed seconds, frozen at
  the tool's terminal result, including errors and cancellation. Retried attempts
  restart the execution clock within the same logical invocation. Timing is
  process-local, not inferred from history timestamps: resumed records and
  attached/replayed streams without trustworthy execution timing omit duration.
  Completed durations survive a history refresh within the same process/session.
  A stable 12-hex invocation fingerprint keeps calls distinguishable without
  crowding the summary (deduplication uses the full identity, not this label).
  Raw arguments, shell commands, output and file diffs are hidden by default;
  failures retain the first actionable error line and uncertain effects stay
  visibly `effect unknown`. Unknown tools fall back to their tool name.
  `Ctrl+O` shows full recorded arguments/output and colored file diffs, plus
  the full invocation ID and original provider call ID; it toggles back.
  Operation IDs keep live/replayed calls deduplicated across attach/reconnect;
  retries update the same logical invocation. Legacy records without operation
  identity use deterministic message/block IDs and cannot promise live replay
  deduplication. No configuration or migration is required, including on resume.
- The composer keeps a prompt history: `↑`/`↓` walk back and forth through the
  lines already submitted, and `↓` past the newest one restores what was being
  typed. It starts from the prompts the session already had, so a resumed
  session can recall its own, and switching sessions with `/resume`, `/fork`
  or `/new` replaces it with the new session's prompts. It is not persisted
  across runs.
- The composer shows at least 3 input rows even when empty or short, and
  grows with wrapped input up to 12 rows before it scrolls instead of
  growing further.
- Mouse wheel scrolls the transcript. To select across screens, drag with the
  left button held to the top or bottom of the transcript and keep it there.
  The transcript scrolls and the selection grows until you release the button
  or move away from the edge. Releasing copies the selected text without gutters
  or padding, preserving code indentation. Any key/wheel clears the highlight.
  Clipboard support requires a host helper.
- The task panel shows up to four rows for this session's queued/running
  children; `/agents` includes other sessions and completed tasks.
- The footer shows model, approval mode, token totals/cache share, context,
  sandbox, effort, workspace and session ID; narrow terminals clip the tail.
  The totals are the whole session's: a sub-agent's tokens are added to them
  when its task finishes, and they survive resume, `--attach` and forks.
  Cached share is cached/input tokens and is omitted if any report, including a
  sub-agent's, lacks its breakdown. In `GET /v1/usage`, absent cache breakdown
  means unknown (`null`), not zero. Provider operations and actual HTTP attempts
  are counted separately.
- If the terminal is smaller than `40x8`, Otto shows a resize message.

### Workflow observer

Press `F7` in the main conversation to see workflow **runs** in this workspace.
You do not need to open the page first: while a run is active, the main view
shows workflow activity and the key to open the observer. Runs waiting for
approval are identified separately. The hint disappears once no runs are
active, without adding messages to the conversation. F7 is fixed. If an existing sub-agent
observer binding already uses F7, that binding keeps precedence and the
workflow activity hint omits the shortcut.

Read the graph from left to right. Each node is a **step**, not a distinct
agent: two steps may call the same agent, and an approval step calls none.
Branches show dependencies; a step does not have to wait for unrelated work
in the same column. Icons and colors reflect recorded step status: green ✓
succeeded, cyan ▶ running, yellow ◇ waiting, red ✕ failed, magenta !
interrupted, gray ⊘ canceled, ○ pending and ◌ ready. A step with all its
prerequisites satisfied is not shown as running until it actually starts. The
second line of a node shows its agent and the duration of its current attempt,
`×N` from the second attempt on, and `reused` when the result came from the run
this run was forked from; an approval step shows how long it has waited.

The first header line shows the workflow, run id, run status, start time,
duration and model. The second line counts steps per status. When a run is
opened, the first failed step is selected, otherwise the first waiting, then
the first running step, otherwise the first step; later refreshes keep your
selection.

| Key | Effect |
| --- | --- |
| `←`/`→` | Select a prerequisite or a dependent step |
| `↑`/`↓` | Select another step in the same column |
| `Enter` | Show the selected step's details on the whole page |
| `PgUp`/`PgDn` | Scroll the details |
| `i` | Show the run's model, times, fork source and input (first 512 characters) |
| `t` | Show the run's events, newest at the bottom |
| `r` | Choose another run |
| `Esc` | Return to the graph, or from the graph to the conversation |

At 120 columns or more, the details of the selected step stay beside the graph
and follow the selection. They list the step's kind, agent, attempt, start and
end times, duration, the status of each prerequisite and dependent step, and
the error with its own line breaks. For a step that has started, **Activity**
shows the last 20 entries of its current attempt's transcript: assistant text
(up to 6 lines each) and tool calls with the first line of their result
(✓ succeeded, ✕ failed, … still running). It is refreshed every 2 seconds
while the step runs; reasoning and prompts are not shown, and tool output was
already redacted when it was saved. Below that they show each attempt with its
status, start time, duration and the first line of its error; for an approval
step the request's status, times and prompt; the step's prompt and result (the
first 2,048 characters of each); and the step's events. These are read when
you select the step and refreshed every 2 seconds until the step has finished.
The event list (`t`) follows the newest events until you scroll up with
`PgUp`. Times use the terminal's time zone.
The observer is read-only: opening a gate's details does not decide it.
An attached terminal reads the server session's workspace, not the local
terminal's files. Update both `otto` and `otto serve` when upgrading. Other
programs can read the same data over HTTP; see
[workflow observer routes](servers-and-connectors.md#workflow-observer-routes).

### Sub-agent observer

By default, `F6` toggles the read-only **Sub-agents** page and `Esc` returns
to the main conversation. On a Mac, a function key may require `fn`; Control-arrow
shortcuts are not bound by default because macOS uses them to switch desktops.
The main composer draft, cursor and conversation scroll position are preserved;
switching pages does not pause the parent or its children.

While any sub-agent is queued or running, the main footer shows one contextual
hint: `Press F6 to view sub-agent observer` by default. It uses your configured
`toggle` key, or `open` when toggle is disabled, in both local and attached TUIs.
The hint disappears when no children are queued/running or the observer is open;
it does not add conversation messages. Status notices stay first, and narrow
terminals clip the footer's tail without adding a row.

Customize these actions in your user configuration (including a file selected
with `--config`):

```toml
[ui.observer]
toggle = "Alt+o"
open = ""             # empty disables this binding
back = "Esc"
```

For the original directional layout, set `open = "Ctrl+Left"` and
`back = "Ctrl+Right"` after resolving the operating-system shortcut conflict.
Omitted settings retain their defaults; binding names are case-insensitive.
Use function keys (`F1`–`F12`) or supported modified keys such as `Alt+o` and
`Ctrl+Left`. Terminal control aliases and reserved application controls (such as
`Ctrl+C` and `Ctrl+End`) cannot replace observer bindings. Keep at least one
entry and one return action enabled. Invalid or conflicting bindings produce
an error before raw mode starts. The help and observer header show the configured keys. These are local client
preferences, including for `--attach`: project configuration cannot replace
them, and editing them requires restarting the TUI.

Use `Tab` / `Shift+Tab` to focus the next/previous task; when the terminal is
short, focus moves between pages automatically. `PgUp` / `PgDn` scroll the
focused pane, `Home` shows its oldest retained output and `End` resumes following
new output. Mouse wheel scrolling and clicking a visible pane change its scroll
or focus without editing the main conversation.

Each child has a vertically stacked pane with its task ID, name, status and
description. Queued and running panes start expanded; succeeded, failed,
canceled and interrupted panes start compact, retaining their header while
saving transcript rows. Press `Enter` on the focused pane or click its title to
toggle it. A manual expand/collapse choice remains in effect as task snapshots
update for the current observer session; without a manual choice, terminal
status changes automatically compact the pane. Tab focus and height-aware page
navigation keep visible panes reachable in both local and attached TUIs. Pane
output remains retained when compacted. The observer has no composer: typing,
Enter and pasted text cannot submit prompts or steer a child. Approval panels
still use the existing approval flow and take precedence over the observer;
observing a task never grants permission or changes its sandbox.

The observer uses bounded, redacted runtime snapshots rather than model-driven
status queries. Native child text and tool activity can update before the child
finishes; internal reasoning is omitted. Long transcripts retain a bounded recent
tail, and the page explicitly indicates when only recent tasks are shown; use
`/agents` on the main page to inspect older tasks. The attached TUI uses the same
server snapshot contract. Stored child history is used when reopening a parent
session; missing history and disconnected/query failures are shown explicitly rather than
as an empty successful transcript. External ACP adapters currently show reported
tool titles/status and completed reply text, not streaming reply text or full
tool output; their panes explicitly identify this limitation.

No feature flag, additional credentials or permissions are required. Build and
install through the normal `make install` path. After upgrading, stop and restart
Otto, including `otto serve` for attached sessions, so both ends understand the
observer endpoint. If an attached query fails, check that serve is reachable and
up to date; the last successful pane contents are not evidence that a child is
still running.

### TUI keys

| Key | Action |
| --- | --- |
| `Enter` | Submit the current prompt, or run the highlighted slash-command suggestion |
| `Tab` / `Shift+Tab` | Complete a composer suggestion, or move focus within a feature screen |
| `↑` / `↓` | Recall the previous or next submitted prompt, or select a slash-command suggestion |
| `Shift+Enter` / `Alt+Enter` | Insert a newline in the composer |
| `?` | Open the help overlay when the composer is empty |
| `Ctrl+O` | Toggle a tool call between its folded summary and full arguments/output |
| `F6` (configurable) | Toggle the read-only sub-agent observer; `[ui.observer]` customizes toggle/open/back bindings |
| `F8` / `F9` (local macOS TUI) | Paste an image from the clipboard / remove the last draft image |
| Left-button drag | Select text and copy it on release; hold at a transcript edge to scroll and extend the selection |
| Mouse wheel, `PgUp` / `PgDn` | Navigate the focused screen control, or scroll the transcript |
| `Home` / `End` | Move the cursor to the start or end of the composer |
| `Ctrl+End` | Jump to the transcript bottom and resume following new messages (with no feature screen open) |
| `Ctrl+A` / `Ctrl+E` | Move the cursor to the start or end of the current composer line |
| `Esc` | Return or dismiss the active screen; at the composer, deliver queued guidance now, or cancel the active turn when nothing is queued |
| `Ctrl+C` | Cancel the active turn; when idle, a second press within one second clears and quits |
| `Ctrl+Z` (Unix) | Suspend the TUI and return the terminal to the shell; use `fg` to resume the same session and draft |

On Unix terminals with shell job control, `Ctrl+Z` restores the terminal before
suspending Otto. Run `fg` in that shell to resume and redraw the TUI, preserving
the session and unsubmitted input. This pauses the local process; it does not
start a detached background agent. With `--attach`, only the TUI client is
suspended; the separate `otto serve` process and its session keep running.

#### Image input on macOS

In the local TUI, copy a screenshot or image to the system clipboard and
press `F8`. To attach a readable PNG or JPEG file instead, enter
`/attach-image /path/to/image.png`; spaces in the path need no quoting. If a
source app copies only a file reference, save the image as a regular file and
use the file command. Otto does not open paths copied to the clipboard.

The composer shows numbered attachment labels, not thumbnails. Press `F9`
to remove the last image. Attach up to four images; press `Enter` on an idle
TUI to send them with or without text to a model that accepts images. Pending
images cannot be queued as guidance. Draft images are not uploaded or saved;
sent images are stored in the session history and can be replayed as context.
This feature is not available in the attached TUI or the line REPL.

### The TUI attached to `otto serve`

```bash
otto --attach [--socket PATH] [--resume ID | --continue]
```

`otto --attach` runs the TUI as a client of a running `otto serve`. Sessions,
models, and tools run in the serve process, so one session can be open in
this terminal, in the web UI, in other `otto --attach` terminals, and in
`otto acp --attach` (the process `otto-connect` starts for chats) at the same
time. The attached process runs no model or tool and reads no provider
credentials. The socket defaults to `[server].socket`, then
`~/.otto/otto.sock`; TCP is not supported. stdin and stdout must be
terminals.

- Without a session flag, it opens a new session in the `--cwd` workspace,
  which `otto serve` must admit (see [Workspaces](servers-and-connectors.md#workspaces)).
- `--continue` opens the newest session of that workspace, or a new one when
  the workspace has none.
- `--resume ID` opens the session with that id, as `/session` and the web UI
  show it.
- `--attach` cannot be combined with `serve`, `--prompt`, `--no-session`,
  `--archive`, or `--ui repl`.

At startup it requests `GET /healthz` and opens the session. If either
fails, it prints `otto serve is not reachable at <path>: <error>` to stderr
and exits with status `1`.

Turns:

- A prompt is sent with `POST .../turns` and `"queue": true`, so it waits in
  serve's [turn queue](servers-and-connectors.md#turn-queue) while another client's turn runs. The
  prompt appears in the transcript when serve's `user_message` frame for the
  turn arrives. Terminal prompts contain text only.
- Ordinary text submitted while a turn runs is queued as the next turn. Ctrl+Enter requests an interruption and prioritizes that prompt next when the terminal supports modified keys; otherwise it has no effect. Interruption does not roll back work already done. See [Local input IDs and recovery](#local-input-ids-and-recovery) for status and withdrawal details.

  into an empty composer for editing after the runtime confirms withdrawal.
  Guidance that wins the race and is
  delivered is not restored, and a new draft is never overwritten. Delivered
  guidance is session history and cannot be withdrawn. The guidance state is
  also available over HTTP (see [HTTP API](servers-and-connectors.md#http-api))
  as `GET /v1/sessions/{id}/tasks/steer`. An
  interrupted turn that never delivered it is
  reported with the text. If the turn has just ended, the text becomes
  a new turn; when an approval is pending, resolve that approval first. Use an
  explicit `/queue` command when the text is a separate follow-up task. Slash
  commands submitted while a turn runs retain their command-specific behavior.
- A turn started by another client of the session (the web UI, a chat, or
  another terminal) is shown while it runs: the transcript is reloaded up to
  that turn, then its prompt and events follow. A turn that started and
  finished between two status updates is shown by reloading the history.
- `Esc` with no guidance queued, and `Ctrl+C` at any time, cancel the turn
  being shown, including a turn another client started.
- An elevated `bash` command opens the approval dialog when serve reports it
  (see [Approvals inside a turn](servers-and-connectors.md#approvals-inside-a-turn)). **Allow** allows
  it and **Deny** denies it. `Esc` dismisses without deciding. If another client decides first, the dialog
  closes and the transcript shows `Approval <id> decided elsewhere:
  <decision>`.
- The footer, `/session`, and `/sandbox` show the serve process's session,
  model, and sandbox. The sub-agent panel shows the session's tasks from
  serve, and `/agents` reads serve's task records.

Commands available while attached: `/help`, `/init`, `/session`, `/new`,
`/clear`, `/resume` (the sessions of the workspace), `/fork`, `/rename`, `/compact`,
`/context`, `/agents`, `/workflows`, `/model`, `/thinking`, `/memory`, `/remember`, `/skill`,
`/permissions`, `/sandbox`, `/sandbox reload`, `/sandbox allow|network|exclude`,
`/approve [<id>]`, `/approve <id> always`, `/task`, `/tasks`,
`/timers`, `/mcp` (status only), `/archive`, `/delete`, and `/exit`.
Under `--attach`, `/model` and `/thinking` change the current session only, and
`/thinking <level> --save` reports that nothing was saved; neither writes the
configuration file. Under `--attach`, `/archive` and `/delete` act on sessions
by id, and retiring the current session opens a new session in the workspace.
Every other command prints `/<command>: not available with --attach` and does
nothing: `/login`, `/logout`, `/mcp login`, `/inputs`, and `/recover`.
Under `--attach`, `/sandbox allow|network|exclude` and `/approve <id> always`
write the change to the serve process's configuration file, and the sandbox
change is applied to every loaded workspace.

If a request to serve fails to connect, or the status stream or a turn's
event stream ends without that turn's `turn_end` frame, the transcript shows
`disconnected from otto serve` and the TUI retries every second. Prompts,
approval answers, `/new`, `/resume`, `/compact`, and `/sandbox reload` sent
in that state are refused with the same line. When serve
answers again, the TUI opens the same session, reloads its history, shows
`reconnected to otto serve`, and follows a running turn again. A turn that
was running when the connection was lost keeps running in serve.

### REPL behavior

- One prompt per line, entered at a `❯ ` prompt — the same marker the TUI
  puts in front of a prompt in its transcript.
- `Ctrl+C` during an active provider call, tool run, or compaction cancels only
  that turn and returns to the prompt; `Ctrl+C` while idle exits with status 130.

### Herdr

Herdr TUI and Herdr App / Core use different integrations and do not share
terminal sessions.

#### Herdr TUI

When Otto starts in a [Herdr TUI](https://github.com/herdrdev/herdr) pane, it
reports its lifecycle over the socket Herdr exposes in the environment. The
pane appears with the agent label `otto` and these states:

| Otto | Herdr state | What it means |
| --- | --- | --- |
| Otto starts | `idle` | the pane becomes the agent `otto` right away, before the first prompt |
| A turn is running | `working` | the model is working |
| A tool call waits for your decision | `blocked` | the sidebar marks the pane, and `herdr agent wait <pane> --until blocked` returns |
| The turn ended | `idle` | Otto waits for input |

- Start Otto in a pane the usual way: `herdr pane run <pane> otto`, or type
  `otto` in a split. Herdr does not detect Otto by itself, so
  `herdr agent start --kind otto` is not available; the pane command is the way
  in.
- Otto reports state and session only, so it does not name itself: address it
  by the pane it runs in, as in `herdr agent prompt <pane> ...` and
  `herdr agent wait <pane> --until blocked`. For a name, rename it in Herdr
  once (`herdr agent rename <pane> otto`); `herdr agent list` and the agent
  panel show the label `otto` either way.
- Otto reports the session file and the command that resumes it
  (`otto --resume <session file>`), which is what Herdr needs to restore the
  session after its server restarts. Otto itself never depends on that.
- Reporting happens only inside a Herdr pane, and only for the frontend that is
  the pane's agent: `otto serve`, `otto acp`, `otto --attach` and `--prompt`
  runs do not report.
- The TUI uses the terminal's alternate screen, so `herdr agent read` sees only
  the current viewport. Ask Otto to write a long answer to a file when you need
  all of it.

#### Herdr App / Core

Start `otto` or `otto --attach` in a terminal managed by the Herdr App or
[herdr-core](https://herdr.dev/core/). With the Core CLI, for example:

```sh
hc run --bg --name otto otto
hc get otto --json
hc attach otto
```

Core reads Otto's [OSC 7501 status](#rex-terminal-status) from the terminal,
without the Herdr TUI socket integration. For `otto --attach`,
the client in that terminal reports the state, not `otto serve`. If status is
missing, check that the terminal is managed by Core and restart the Otto TUI
client with an updated build.

Attach to the terminal and use Otto's approval UI to review or decide a request.
The status report does not carry approval details, grant permissions, or give
Core the session file and resume command that Otto sends to Herdr TUI.

## Slash commands

In the TUI, typing `/` opens a filtered suggestion panel; `Enter` executes only
an exact command. In the REPL, type the command and press `Enter`.

Shared commands:

- `/help` shows command help.
- `/init` asks the agent to inspect the repository and create a concise root
  `AGENTS.md` contributor guide. If the file already exists, it is left unchanged.
- `/session` shows session details (ID, path, provider, model, thinking effort,
  and sandbox state, plus the session name once `/rename` has set one).
- `/new` closes the current session and starts a fresh one in the same process.
- `/delete` permanently deletes the current session after an explicit
  irreversible confirmation, then starts a fresh session. It removes the
  session history and its associated sub-agent transcripts, sidecars, and
  lease/queue state. Busy sessions cannot be deleted. For session selection,
  the TUI also provides a Delete picker with the same irreversible confirmation.
  Archiving is different: it remains recoverable and does not reclaim disk space;
  see [Session lifecycle](interactive-use.md#session-lifecycle).
- `/clear` is an alias for `/new`: it starts a fresh session, so the transcript,
  context counter, and per-session usage reset together.
- `/fork` opens a picker of the current session's prompts that start a turn,
  newest first. `Enter` writes a new session with the history before that
  prompt's turn, switches to it, and puts the prompt in the editor without
  sending it. See [Sessions](interactive-use.md#sessions). Without `--attach` it is rejected
  while a turn is in flight; in `--no-session` mode it reports that session
  persistence is disabled.
- `/rename <name>` renames the current session. The new name is written as
  append-only session metadata and is shown in session lists. It is rejected
  while a turn is in flight.
- `/model` shows the current `provider/model_id` and effort. In the TUI, bare
  `/model` opens a picker that lists `provider/model_id` for every configured
  model table, grouped by provider, followed by a reasoning-effort picker whose
  default selection is the current effective effort; `Enter` applies it for the
  process and `s` saves the selection as `default_model`
  ([selectors](getting-started.md#providers-and-models)). Resuming another session keeps
  the current selection, including reasoning effort; it does not restore that
  session's historical model settings. In the REPL, use
  `/model PROVIDER/MODEL_ID --thinking LEVEL [--save]`. After a typed
  `/model PROVIDER/MODEL_ID` switches, the REPL replies `Switched to model
  <selector> (type <type>, thinking <effort>). Set as default model.` and the
  TUI replies `Switched to model <selector> (type <type>). Set as default
  model.`; both write `default_model` to the host configuration. When that
  write fails, the reply instead ends with `but the default model was not
  saved: <error>` (REPL) or `The default model was not saved: <error>` (TUI),
  for example when the configuration file cannot be written.
  The switch itself still applies to the running session.
  Changing the model or reasoning effort keeps the session's running
  sub-agents, pending notifications, timers and MCP servers; only the model
  connection and system prompt are rebuilt. `/new`, `/load`, closing the
  session and exiting the process cancel its sub-agents and stop its MCP
  servers.
- `/thinking [LEVEL] [--save]` shows or changes the current reasoning effort.
  Use `unset` or `default` to omit the provider reasoning-effort field.
- `/compact [focus]` creates a manual context checkpoint, or reports
  `[context] no-op` when nothing can be compacted.
- `/sandbox` shows the sandbox state now in effect. `/sandbox reload` re-reads
  `[sandbox]` from the config file and applies it to the running process,
  printing the new state. It is rejected while a turn is in flight, and a
  failed reload keeps the previous sandbox in place. `allow_env` and `driver`
  changes, and a sandbox that was unavailable at startup, still need a restart.
- `/sandbox` also lists each `read_paths` entry that is not below any denied
  path (`Sandbox read_paths <path>: not below any denied path; remove it from
  read_paths`) and each built-in denylist entry that contains a writable root
  (`Sandbox deny_read_paths <path>: contains a writable root; not applied`).
  See [the read denylist](safety-and-tools.md#a-sandboxed-command-reads-every-path-except-the-read-denylist).
- `/sandbox allow <path>` adds one path to `read_paths` and reloads, so a
  command that the sandbox denied can read it. The path must be covered by the
  read denylist; otherwise the command reports `path is already readable; no
  read_paths entry is needed` and changes nothing. The path is resolved to an
  absolute, symlink-free path first and must exist; it is written to
  `[sandbox].read_paths` in the config file, so it also applies to later
  sessions. In the TUI the resolved path is loaded before a confirmation screen
  whose selected action is `Cancel`; applying it also asks Otto to retry the
  command that failed. The model can also request the same persistent read
  grant through Bash's `sandbox_read_path` argument. Otto shows an approval
  dialog in the TUI or an Allow/Deny card in Telegram, including
  the resolved path and the fact that it will be saved. This grant is always a
  user decision, whatever the session approval mode. Approval updates
  `read_paths`, reloads the sandbox, and asks the model to retry the command
  inside the sandbox. Denial or expiry leaves the configuration unchanged.
  This also works through `--attach`.
- `/sandbox network allow|deny` sets `[sandbox].network` the same way. In the
  TUI, `/sandbox network` without a mode opens a picker with the current mode
  marked.
- `/sandbox exclude <entry>` appends one entry to `[sandbox].excluded_commands`
  and reloads. The entry is validated first, and an entry already in the list is
  not repeated. In the TUI, this explicit command returns success or failure
  inline in the transcript, without opening a result dialog or requiring dismissal.
  Success identifies the saved rule and configuration file, confirms immediate
  reload, and asks Otto to retry a command blocked by the sandbox; failures show
  the validation or configuration error without asking the model to retry.
  The rule persists across restarts; no restart is needed to apply it. Other
  approval requirements still apply to matching commands. This command is not
  available with `--attach`. Removing an entry has no command: edit the config
  file and run `/sandbox reload`.
- If any of these changes is written but the sandbox rejects it, the configuration
  file is rolled back to what it held before and the previous sandbox stays in
  place.
- `/approve <id>` grants one pending elevated Bash command and immediately asks
  Otto to retry it. The grant is tied to the current session and exact command,
  is consumed once, and remains pending until it is replaced, consumed, or Otto exits.
- `/approve <id> always` first adds the pending command, exactly as approved,
  to `[sandbox].excluded_commands` (see [`[sandbox]`](getting-started.md#configuration)) and
  reloads the sandbox, then grants the pending command once as `/approve <id>`
  does. From then on the same command line, in this and later sessions, runs
  unconfined with no escalation approval; the same program with other
  arguments stays sandboxed. A command in a
  [classified class](safety-and-tools.md#classified-commands-wait-for-approval-inside-the-sandbox),
  such as `gh pr create`, still asks on each run. Otto refuses, writes nothing, and states the reason when:
  - the command is not simple (it chains, redirects or substitutes), or it
    contains `*`;
  - the first word is not a bare program name looked up on `PATH`: it contains
    a quote, a backslash, `=`, `/` or `~`. A path such as `./build.sh` or
    `/abs/dir/tool` can name a file in the workspace or in the sandbox's
    private temporary directories, which the model can rewrite;
  - the program runs another command given as an argument: shells and command
    runners such as `sh`, `bash`, `env`, `sudo`, `xargs`, `python3`, and
    `git`, which runs programs named by aliases (`alias.<name> = !...`) and by
    its configuration;
  - the program runs files from the working directory, so a fixed command line
    would still run whatever the model last wrote there: build and package
    tools such as `make`, `cargo`, `npm`, `go`, `pytest`, `docker`, and `awk`.

  Use `/approve <id>` for those. An exact entry still runs whatever files its
  arguments name: approve `always` only for a command whose arguments do not
  point at files the model can write. To exclude every invocation of a program
  deliberately, write `/sandbox exclude '<program> *'`. Entries of the form
  `<program> *` that earlier versions added are kept as they are.
  `/sandbox exclude 'git *'` is accepted, and it removes the protection
  described in
  [Git metadata is read-only](safety-and-tools.md#git-metadata-is-read-only-in-the-seatbelt-sandbox)
  for git commands.
- `/skill` opens the skill manager in the TUI; text frontends list the current
  session's available skills. `/skill <name>` displays one skill's description,
  location, contract-check status, and instructions, without executing it.
  `/skill set <name> enabled|disabled` saves its configured state. See
  [skills](memory-and-extensions.md#skills) for management and restart behavior.
  `/skills` is not a command.
- `/mcp` shows every configured MCP server and its connection state.
  `/mcp login <server>` signs in to one HTTP server that uses OAuth. See
  [MCP servers](memory-and-extensions.md#mcp-servers).
- `/login` runs the same ChatGPT sign-in flow as `otto login` without leaving
  the session, and reports `Restart Otto to use the new credentials`;
  `/login status` prints the sign-in state. On a non-`chatgpt` provider it
  answers that there is nothing to sign in to. `/logout` removes the stored
  credentials. See [ChatGPT subscription](getting-started.md#chatgpt-subscription).
- `/agents` lists sub-agent tasks recorded in `~/.otto/tasks.db` by every
  session of every Otto process on this machine, newest first, running or
  finished (see [Sub-agent task records](servers-and-connectors.md#sub-agent-task-records)). The REPL
  prints the latest 50 as one line each: parent session, task id, agent,
  status, created time, and the description (or the start of the prompt). The
  TUI opens a panel; see TUI-only commands. `/task` lists, inspects, or cancels
  tasks in only the current session; `/tasks` remains accepted as a compatibility
  alias for the list.
- `/exit` exits when idle (REPL EOF also exits).

TUI-only commands:

- `/context` opens a centered panel that lists what a provider request contains:
  the system prompt parts (base, environment, workspace instructions, skills,
  agents), built-in and MCP tool definitions, the compaction summary, the
  memory recall, and each message. The panel has two bases. The last sent
  request is the last ordinary request this session handed to the provider,
  after provider hooks and the redaction guard; its notice line shows the send
  time and estimated tokens, and its memory recall is the request-local memory
  message at its position in the request. It is shown first when a request has
  been sent. The next request is projected from the current session; it has no
  recall for the next turn yet, and it lists the previous turn's recall and
  [retraction notices](memory-and-extensions.md#retraction-notices) as a
  separate item without a position. After `/compact` the last sent request is
  still the one sent before the checkpoint, so compare its send time. The title shows the model, the estimated total
  of the next request against the context window, the last provider-reported
  input tokens, and the automatic compaction threshold. Token numbers are
  estimates (about 3 bytes per token), not tokenizer counts. The report is
  taken when the panel opens.
  Keys: `↑`/`↓` select; `Enter` expands a section or opens an item's full text
  (`↑`/`↓`/`PgUp`/`PgDn` scroll it); `r` switches the basis; `o` switches between
  grouping by section and request order; `/` starts a search; `Esc` returns
  from details or closes the panel. Request order has one row per item with its
  position, estimated tokens, and "To end", the estimated tokens of all items
  after it. Request order is Otto's order: system prompt, tool definitions,
  messages. A provider adapter may serialize the tools before the system
  prompt. The search lists the items whose label or text contains the typed
  text (ASCII case-insensitive) in request order, with a one-line excerpt
  around the first match and the match count. Backspace on an empty search
  leaves it; `Esc` closes the panel. The search takes typed characters; pasted
  text is not inserted.

  After the sections, grouped by section shows `Not in next request (N)`: the
  session messages on the active path whose text the next request does not
  contain, with their estimated tokens and no share of the request. `Enter`
  lists them with label, tokens and reason, and `Enter` on one opens its text.
  The reasons are: `replaced by the compaction summary`; `user message cut at
  2,000 characters in the summary` and `user message dropped from the summary
  (16 KiB cap)`, for a summarized user message that the summary's
  `<user-messages>` block carries cut or not at all; and `changed or left out
  by the request projection` (a context edit, the shortened Bash output of an
  old transcript, or a message covered by a provider-held checkpoint, which
  Otto cannot read). A summarized user message whose full text is in the
  `<user-messages>` block is in the request and is not listed; the section's
  detail gives the count. The search also matches the label and text of these
  messages. Their rows follow the request matches, with `—` as position and "To
  end" and the name prefixed `not in next request · <reason> ·`, and the
  description states both counts (`3 in the request · 2 not in the next
  request`; `in the last sent request` when that is the basis). Request order has no such rows. The comparison is by text and
  against the next request, also when the panel shows the last sent request:
  the session as it was at that send is not recorded. The messages are read
  from the session file, so the section is absent in a session without one
  (`--no-session`, or before the first message). These are not listed: memory
  records the recall budget left out, full tool output that was sent only
  within its own turn, and a compaction summary that a later checkpoint
  replaced. The report keeps at most 8 MiB of text for these messages, newest
  first; an older message keeps its label, tokens and reason, and its document
  says the text was left out for size.
- `/agents` opens a centered panel of recorded sub-agent tasks, newest first, with
  status, agent (`default` when none), description, workspace, parent
  session, created time, duration, steps, tool calls, and tokens. It starts
  with this workspace's tasks; `w` toggles between this workspace and all
  workspaces, and `s` cycles the status filter through all, queued, running,
  succeeded, failed, canceled, and interrupted. `↑`/`↓` or `PgUp`/`PgDn`
  select, `Enter` opens the task's prompt, result or error, and child
  transcript (`↑`/`↓`/`PgUp`/`PgDn` scroll it), and `Esc` goes back one
  level. The panel re-reads `tasks.db` every 2 seconds while it is open,
  including while a turn is running. `/agents` can also be opened while a
  turn is running (streaming, or waiting on a sub-agent): typing it and
  pressing `Enter` opens the panel instead of queuing it as the next prompt.
  `Esc` closes the panel (or leaves its detail pane) without cancelling the
  turn; a second `Esc`, with the panel closed, cancels the turn as it always
  does.

- `/resume` opens a centered panel of the up to 50 most recently modified valid sessions
  for the current canonical workspace. `↑`/`↓` or `PgUp`/`PgDn` to navigate,
  `Enter` to resume, `Esc` to close. It does not search other workspaces. Each
  session id appears once: files that share one (a copy beside the original,
  for example) collapse to the newest-modified file.
- `/archive` opens the same panel to archive a session. `Enter` on a non-current
  session moves it into `archive/` and shows `archived session <id>`. `Enter` on
  the current session archives it and starts a fresh session. `Esc` closes
  without archiving. It is accepted only while idle (a turn, `/new`, or
  `/resume` in progress is rejected) and reports `no active sessions found`
  when the workspace has none. In `--no-session` mode it reports that session
  persistence is disabled.

In the REPL, `/archive` archives the current session and starts a fresh one,
printing the archived path and the new session ID.

## Sessions

Otto writes append-only JSONL in the **Pi session format version 3**, compatible
with the public session format and `SessionManager` API in Pi 0.84.3. Otto
keeps its own storage root, separate from Pi:

```text
~/.otto/sessions/<workspace-key>/<session-id>.jsonl
```

For record types, payloads and model-context visibility, see the
[Session JSONL reference](#session-jsonl-reference). The lifecycle sections below
cover opening, archiving, forking and recovering sessions.

### Session credential redaction

New session content is protected by default with local, best-effort credential
detection in addition to known-value secret replacement. This covers recorded
user/model text, reasoning, tool arguments/results, compaction summaries and
selected task/hook records in parent and child transcripts. Pending-input
mailbox sidecars sanitize the disk copy while keeping the live queue intact.

Recognized forms include common cloud access keys, OAuth client secrets,
credential/password fields, bearer/basic authorization, private-key blocks,
credential-bearing connection URLs and DSNs, English BIP-39 wallet phrases
with valid checksums, and Bitcoin WIF keys. Public wallet addresses and arbitrary
hashes are not automatically removed. Detection runs offline and adds no
runtime dependency. See the [rules and provenance](../development/credential-detection.md).

Recording sanitation never substitutes sanitized arguments into live tool
calls. Live execution uses the original arguments subject to the placeholder
validation below. Resuming restores the sanitized text, so
removed credentials cannot be recovered from history. Calls whose recorded
arguments contain redaction markers are not automatically replayed after a
crash. Existing logs are left as they are.

Model-bound tool results carry an `otto_redaction` notice when content was
hidden: `status="partial"` means some content remains visible; `status="withheld"`
means only placeholders remain. Fixed reasons distinguish credential detection,
personal data and previously redacted/mixed content. These annotations are added
only to the provider-bound copy: live tool output and its JSON formatting are not
wrapped or annotated, and new notices are not appended to session history.

Internal private-use markers (`U+E000` through `U+E03F`) and typed personal-data
placeholders such as `<EMAIL_1>` represent withheld content. They are not source
text or evidence that a search found nothing. The system prompt tells the model
to use surrounding non-sensitive context, never reconstruct hidden content with
encodings or character codes, and explain when withholding blocks progress.
`grep`, `find`, `read`, `ls`, `edit`, `write` and `bash` reject placeholder-bearing
arguments before execution with `redacted_input`; hook rewrites are checked too.
Use fresh non-sensitive context instead of copying a placeholder into a command,
path, search or edit. A genuine zero-match `grep` returns `No matches.`

The heuristic preserves public API-key environment references and unquoted,
semicolon-terminated source calls containing only names/references, for example
`let mut api_key = String::new();`. Quoted values and arbitrary identifiers remain
subject to credential detection. Registered secret values still take precedence,
including when a secret happens to equal one of those source expressions or
public names. Existing recorded placeholders are not restored automatically.

Session JSONL is still plaintext. This is not complete secret detection:
unknown formats, encoded/transformed values, non-English wallet phrases,
images/binary wallet files and business-confidential prose may remain.
Approval content retains its [scanning exception](safety-and-tools.md).
Streaming terminal/client output, command-output overflow files, reminder
storage, task databases, generated reports and other tool-created files do not
gain this additional recording scan. Treat those files and sessions as
sensitive; `--no-session` keeps the transcript in memory only.

### Session lifecycle

A new session file is created lazily: starting Otto reserves a session, but the
JSONL file is only written on the first user prompt. Starting and quitting
without a prompt leaves no session file behind. The first records are written
to `<session-id>.jsonl.<hex>.tmp`, synced, and then given the name
`<session-id>.jsonl`, so a process killed during that write leaves no
`<session-id>.jsonl`. It can leave the `.tmp` file, which Otto never reads and
which can be deleted.

```bash
./otto --cwd /path/to/project --continue
./otto --cwd /path/to/project --resume /absolute/path/to/session.jsonl
./otto --cwd /path/to/project --archive /absolute/path/to/active-session.jsonl
./otto --cwd /path/to/project --no-session
```

Notes:

- `--continue` reopens the newest valid Pi v3 session for the current canonical
  workspace. Invalid files and old Otto v1 files are skipped.
- `--resume PATH` reopens a specific valid Pi v3 session only when its recorded
  workspace matches the current `--cwd`.
- Resuming restores conversation history, not model selection. `/resume` keeps
  the running process's current model and reasoning effort. Starting
  Otto with `--resume` or `--continue` uses the resolved startup configuration
  and command-line overrides, not the historical session's model settings.
  Historical model changes remain in the append-only session for tracing.
- Old Otto v1 files are left untouched, are not listed by `/resume`, and cannot
  be resumed.
- `--no-session` keeps history in memory only.
- **Archiving** moves an active session into a sibling `archive/` directory:
  `~/.otto/sessions/<workspace-key>/archive/<session-id>.jsonl`. The move is
  atomic and preserves the file byte-for-byte with its `0600` mode; nothing is
  deleted and no disk space is reclaimed. The `archive/` directory is created
  `0700` on the first archive and is scoped to that workspace, so archiving one
  workspace never affects another. Archived sessions are excluded from
  `/resume`, `--continue`, and the `/archive` picker, but remain resumable by
  explicit path:
  ```bash
  ./otto --cwd /path/to/project --resume ~/.otto/sessions/<key>/archive/<session-id>.jsonl
  ```
  `--archive PATH` archives one active session for the current `--cwd` and
  exits. Archiving is recoverable and reclaims no disk space. It cannot be
  combined with `--continue`, `--resume`, `--no-session`, or `--prompt`.
- `otto delete <SESSION>` permanently deletes one session and exits. `SESSION`
  accepts a session ID or exact name; an ID takes precedence, and a name must
  identify exactly one session. The default interactive confirmation displays
  the session ID. `--force` skips the prompt and accepts only an ID. Deletion
  cannot be undone; it removes the session history and its associated sub-agent
  transcripts, sidecars, and lease/queue state. A busy session is refused.
  Internal file paths are not a user-facing deletion interface.
- **Forking** writes a new session beside the current one whose history is the
  current session's history before a chosen prompt's turn, then switches to
  it with that prompt in the editor, to edit and send again. In the TUI,
  `/fork` lists the prompts that start a turn, newest first; `/fork <id>`
  forks before the prompt with that entry id. The fork keeps every earlier
  entry unchanged, compaction included, so the model sees the same context
  the source had at that point. The source session is never changed. Its
  queued inputs, reminders and sub-agent transcripts stay with it; earlier
  tool results that name a sub-agent task stay as text. A fork never ends
  inside a turn, so opening it starts no turn of its own. The fork's header
  records the source file in `parentSession` and its name is the source's
  name plus ` (fork)`; `/session` shows `Forked from: <id>`.
- **Sub-agent transcripts** are written beside the parent session, in a
  directory named after the parent file without `.jsonl`:
  `~/.otto/sessions/<workspace-key>/<session-id>/<task-id>-<child-id>.jsonl`.
  Each is a Pi v3 session whose header records the parent file in
  `parentSession`; it contains any inherited context, the delegated prompt,
  and every child message and tool call. The file is created on the child's
  first write, with the same `0700` directory and `0600` file modes. Child
  transcripts are not listed by `/resume` or `--continue`. Archiving a session
  moves its transcript directory into `archive/` with it. Under
  `--no-session`, children stay in memory. `/task <id|name>` prints the file
  as a `transcript:` line, and the task JSON carries it as `session_path`. If
  a child transcript cannot be created, only that task fails. A transcript
  starts with an `otto.task_spec` custom entry (task id, name, description,
  model, `context` (`fresh` or `inherit`), and the agent definition if one
  was used) and ends with an `otto.task_result` custom entry (`status`
  `succeeded`, `failed`, `canceled`, or `interrupted`, and the error text). Otto does not
  add these entries to the child's model context. Task ids continue from the
  highest `t<N>` in the transcript directory, so a resumed session does not
  reuse an id.
- **Undelivered notifications** (a finished or reporting sub-agent, a fired
  `remind` timer) are written to
  `<session-id>.inbox.json` beside the session file, mode `0600`, and removed
  from it once delivered to the model. Reopening the session restores them,
  and the REPL, the TUI, `otto serve`, and `otto acp` start a wake turn to
  deliver them.
  A turn started by user input delivers pending notifications before the
  user's message. Each notification has an input id, recorded on the message
  that delivers it, so one appended to the session just before Otto exits is
  not delivered again after the session is reopened. Archiving the session
  deletes the file. When the file cannot be written, `agent_send` and
  `agent_report` return an error and the message is not sent; a background
  notification (a finished task, a timer) stays queued in memory, and a
  timer whose notification was not saved fires again after a restart. An
  unreadable file is renamed to `<session-id>.inbox.json.corrupt-<seconds>`
  with a warning on standard error. `--no-session` keeps notifications in
  memory only.
- **Guidance for a running turn** (steering from the TUI, chat `/steer`,
  HTTP `/tasks/steer`, or ACP) is also written to `<session-id>.inputs.json`
  until it is delivered. Delivery, withdrawal, and every way a turn ends
  remove it. When the Otto process stops during the turn, the turn that
  resumes it after the session is reopened delivers that guidance first;
  the next turn that does not resume it discards it. Guidance that cannot be
  written is not accepted. Guidance a turn ends without delivering — the user
  cancelled it, the provider failed, the turn hit its deadline — is reported
  once, as a visible `agent_steering` context message and a notification
  quoting the message, so an interrupted turn never drops the user's words in
  silence.
- **Agent-scheduled follow-ups** (`task_queue`) are written to
  `<session-id>.followups.json` until their step runs; every way the logical
  task ends removes the rest. When the Otto process stops during the task,
  the wake turn that resumes it runs them afterwards in order, skipping a
  step whose message is already in the session. When the task is not
  resumed (its automatic resume was used, or Otto stopped between two
  steps), the next task discards them and stores a visible notice with
  their count.
- **Queued prompts** waiting for the active turn (`otto serve` turns sent
  with `"queue": true`, which includes the attached TUI and attached ACP, and
  local ACP `/queue`) are written to `<session-id>.turns.json` before they
  are accepted; a prompt that cannot be written is not queued. A prompt's
  entry is removed once it has run, or when it is cancelled, its session is
  deleted, or the session is archived. When the Otto process stops, or
  `otto serve` shuts down, before they run, the next frontend that opens the
  session (`otto serve`, local ACP `session/load`, or the TUI) runs them in
  their original order after the interrupted turn's automatic resume, each
  once: a prompt whose message is already in the session is not run again.
  The first of them delivers a notice saying how many were restored.
  Images in a queued prompt are not saved; the notice says when one was
  dropped. Opening nothing runs nothing. The REPL does not restore them;
  they wait for one of those frontends.
- **Unread parent messages** (`agent_send`) for a sub-agent task are written
  to `<child transcript>.inbox.json` beside the child's transcript. When the
  task is interrupted and later resumed with `agent` `resume`, they are
  delivered before the resume prompt, and the recovery notice counts them.
- Each turn writes an `otto.turn` start entry before anything else and an end
  entry (`completed`, `failed`, or `cancelled`) when it returns. The end entry
  of a failed turn also records the error that ended it, with known secrets
  redacted and truncated to 4 KiB. Neither entry reaches the model.
- Each turn that persists a user message also writes an `otto.memory_recall`
  entry with the IDs and revisions of the memory records rendered into its
  requests, never their text. An empty list means no record was rendered. The
  entry does not reach the model.
- When a session is reopened after its Otto process stopped in the middle of a
  turn (killed, out of memory, crashed, or the host lost power), Otto
  recovers it:
  - Tool calls in the last assistant message without results are run again
    when every one of them names `read`, `ls`, `grep`, `find`,
    `memory_search`, `agent_status`, `agent_yield`, `remind_status`, or `list_models`, the
    tool had the same read-only declaration when the call started, and the
    call was not already run again once. Otherwise the first such call is
    recorded as an error result saying the call may have run, and the calls
    after it as not executed.
  - Otto queues one notification saying the previous process stopped,
    listing the calls run again, the calls without results, and each
    sub-agent task that had not finished. Each listed task is recorded as
    `interrupted`, so the model can continue it with `agent` `resume`.
  - The notification starts a wake turn in the REPL, the TUI, `otto serve`,
    and `otto acp`, which continues the interrupted turn from the transcript.
    The resumed request is a new provider request; partial model output from
    before the stop is not kept. With `--prompt`, the notification is
    delivered before the prompt.
  - Otto resumes a turn on its own at most once. When the resumed turn is
    itself interrupted, the next open records error results for its calls
    without results, queues no notification, and prints
    `recovery: turn <id> was interrupted again after its automatic resume; not resuming`
    to standard error; the next prompt continues normally.
  - A turn that ended with an error or was cancelled is not resumed. Sessions
    written before `otto.turn` entries existed are recovered only when they
    end with calls without results. Nothing is resumed until a frontend opens
    the session; `otto serve` does not reopen sessions on start.
- Local manual and automatic compaction append Pi v3 `type: "compaction"`
  checkpoints carrying `firstKeptEntryId`, `tokensBefore`, optional usage,
  bounded file metadata, `memoryRecords` (the IDs and revisions of the memory
  records rendered into the summarized turns and earlier checkpoints, without
  text), `memoryCoverage` (`complete`; absent means unknown) and
  `memoryRetracted` (the references whose retirement the summary accounts
  for; see [retraction notices](memory-and-extensions.md#retraction-notices)).
  Responses remote compaction instead appends an
  invisible `otto.remote_compaction` custom checkpoint. It is append-only and
  contains provider-owned encrypted context, so a resumed session can return
  it unchanged without exposing it as transcript text.
- Session files contain sensitive prompt text, responses, summaries, tool
  calls, tool arguments, results, and file metadata. Protect them like source
  data. They do not contain provider API keys, OAuth tokens, authorization
  headers, or cookie values, and Otto does not persist private sandbox profile
  paths as runtime metadata.

### Several Otto processes on one data home

Several Otto processes (TUIs, REPLs, `otto serve`, `otto acp`) can run at
the same time with the same `~/.otto`, each on its own sessions.

- A session is open in one process at a time. The process holds an exclusive
  lock on the session file while the session is open; opening the same
  session in a second process fails after 1 s with
  `file is already locked by another process`. To use one session from
  several clients, run one `otto serve` and connect the clients to it
  (see [Agent server](servers-and-connectors.md#agent-server)).
- Workflows of one workspace run in one process at a time, the first that
  starts its workflow runtime there (`~/.otto/workflow-locks/<key>.lock`).
  A TUI or REPL session takes the lock when its runner is built, at session
  start or resume. If another process holds it then, each workflow tool call
  in that session tries to take the lock again; while the other process holds
  it, the call returns `Workflow controller unavailable: workflow runtime is
  already active for this workspace`. The first call after the other process
  exits takes the lock, and the session receives workflow lifecycle notices
  from then on.
  `otto serve` checks the lock when it loads a workspace and again on the next
  workflow request or session start in that workspace (see
  [Agent server](servers-and-connectors.md#agent-server)).
- Memory records, `config.toml`, ChatGPT and MCP OAuth credentials,
  `workspace.json`, `serve-workspaces.json` and the plugin registry are
  written under a file lock and re-read under that lock, so a write from one
  process does not overwrite a write from another. A token refresh adopts a
  token that another process refreshed instead of spending the rotated
  refresh token again.
- The SQLite databases (`usage.db`, `schedule.db`, `tasks.db`,
  `approvals.db`, `workflows.db`, `delivery-receipts.db`) wait up to 5 s for
  another process's write. Startup recovery of pending approvals and Git
  deliveries changes only records whose owning process has exited.
- At most one `otto-connect` runs per user; a second one exits at startup
  (see [Chat connector](servers-and-connectors.md#building-and-running)).

### Continuing a session on another host

A session whose directory `~/.otto/sessions/<workspace-key>/` is on a shared
file system can be continued by an Otto process on another host or container
after the first host is lost. Otto allows one writer per session through a
lease in `<session-id>.lease/` beside the session file.

- The lease is on by default. A new session creates its lease directory on
  its first write, and opening an existing session without one creates it.
  `[failover] enabled = false` turns this off for sessions that have no
  lease directory. Once `<session-id>.lease/` exists, every open, resume, and
  archive of that session uses the lease, on every host, whatever that
  host's `[failover]` setting is. There is no command that removes the lease
  from a session.
- With a lease, `SIGTERM` to the REPL, the TUI or `--prompt` no longer ends
  the process at once; it runs the migration described below. Without a
  lease those frontends are ended by the signal.
- Opening a lease-managed session that another process holds and renews fails
  with `session is held by host <host> pid <pid> (lease epoch <n>)`. When
  the holder exited
  cleanly, the open succeeds at once. When the holder stopped without
  releasing the lease, the open waits 7/6 of `lease_seconds` (35 s with the
  default), then takes the session over. Before it waits, Otto writes one
  notice, `waiting up to <N> s for the session lease held by host <host> pid
  <pid>`, with the wait in whole seconds and the holder from its heartbeat
  (`unknown` and `0` when the heartbeat cannot be read). At startup
  (`--continue`, `--resume`) the line goes to standard error. A session opened
  later by `otto acp` or `otto serve` logs it as `WARN session_lease_wait`
  with the fields `seconds`, `host` and `pid` on the process's standard error.
  A session opened later inside the TUI or the REPL waits without a notice.
  The notice is written before the open and the lease can change in between,
  so it can name a holder that has released or been replaced.
- The wait is skipped when the heartbeat shows a process of the same host
  that no longer exists: same hostname, same machine id (`/etc/machine-id`
  on Linux, the hardware UUID on macOS), and a recorded pid and process start
  time that no longer name a running process. A reused pid, with a different
  start time, counts as not running, and so does a process that has exited
  but has not been waited for by its parent (a zombie). The open then takes
  the session over at once, with the takeover handling described below. The wait remains when the
  machine id is unknown or differs (for example a cloned container with the
  same hostname), when the holder ran on another host, when the process
  still exists, when the state of the process cannot be determined, or when
  the heartbeat was written by an older Otto and has no machine id or start
  time. `otto delete` still refuses an unreleased holder,
  also a stopped one on the same host.
- On a takeover Otto moves the old log to
  `<session-id>.lease/fenced-<n>.jsonl` and continues from a copy that holds
  only its complete records, so a write from the stopped host after that point
  does not reach the session. The session is then recovered as after a
  stopped process (see the session file description above): read-only calls
  without results are run again, other calls get error results, and one
  notification names the stopped host and pid, the calls without results
  (marked "may have run" or "not executed"), and each sub-agent task that had
  not finished, and starts a wake turn that continues the interrupted turn.
  A task that cannot be recorded as `interrupted` is reported as a warning on
  standard error. No notification is queued when there is nothing to report
  (no call without a result, no unfinished task, and the session ends on a
  finished assistant reply), or when sub-agents are disabled or no provider is
  configured.
- The model continues an interrupted task with the `agent` tool's `resume`
  argument (the task id or name) and a `prompt`. The task keeps its recorded
  agent definition, model, and context; `resume` on a task that is not
  interrupted is an error. Empty `agent`, `model`, `name`, and `description`
  values and `context: "fresh"` count as omitted; any other value for those
  arguments is an error. A task that is not continued stays interrupted.
  Effects of calls without results are not undone.
- `SIGTERM` to a process that holds a lease (the REPL, the TUI, `--prompt`, or
  `otto serve`) moves the session to the next host that opens it. Otto
  cancels every running turn, tool call, and sub-agent task, waits until each
  agent has written a result for every call, records each task that was
  queued or running as `interrupted`, queues one notification that says the
  session was moved and lists those tasks in the format above, closes MCP
  servers, marks the lease released, and exits `0`. The next open, on any
  host, takes the session at once, without the 7/6 wait and without moving
  the log, and the notification starts a wake turn there. A running tool call
  is cancelled, not waited for; its result says so. No notification is queued
  when no task was cancelled and the session ends on a finished assistant
  reply. A second `SIGTERM` exits at once without releasing the lease, so the
  next host takes the session over as after a lost host. A scheduler must
  allow more time before `SIGKILL` than the cancellation takes; the
  Kubernetes default is 30 s. A process that holds no lease handles `SIGTERM`
  as it did before: `otto serve` shuts down, and the REPL, the TUI, and
  `--prompt` are ended by the signal.
- A process that holds a lease renews it every third of `lease_seconds`. When
  renewal has not succeeded for 5/6 of `lease_seconds`, or another host has
  taken the session over, the process kills the processes its tools started
  and exits with status `75` without writing. Tool calls and log writes are
  refused once the lease is lost. After the process was stopped (`SIGSTOP`,
  a terminal suspend, a debugger) and resumed, the 5/6 rule is not applied
  at once: the process checks whether another host created a successor
  epoch, and if none exists it renews the lease. It exits as above when a
  successor epoch exists, or when renewal still has not succeeded 3 seconds
  after the stop was noticed. During those 3 seconds a tool call or log
  write is refused when the lease directory cannot be read. A
  process whose renewal is blocked while it keeps running is not affected
  by this and exits at 5/6 of `lease_seconds`.
- On Linux, after each tool call of a lease-managed session Otto runs
  `syncfs(2)` on the workspace's file system before the result is written; a
  sync failure turns the result into an error. A call of a read-only tool
  (`read`, `grep`, `find`, `ls` and the other tools that declare no effects)
  is not followed by a sync. macOS has no such sync, so
  `bash` and MCP effects of a call with a result can be missing on the next
  host.
- Requirements and limits: the file system must make data durable when `fsync`
  returns, show another host's synced data to a later `open`, and provide
  atomic exclusive create and atomic rename. This has not been tested on any
  network file system. Writes the stopped host had already handed to its
  kernel can still reach the workspace, `<session-id>.inbox.json`,
  `<session-id>.reminders.json`, and sub-agent transcripts. The lease assumes
  clock-rate differences and process suspensions between hosts stay under a
  third of `lease_seconds`. Workflow runs, memory, usage, and task records
  stay on the host that wrote them. Every host must run an Otto version that
  checks for `<session-id>.lease/`; an older version writes the session with
  only the file lock.

### Optional Pi interoperability probe

If Pi 0.84.3 (or a compatible package exposing the public Pi v3 `SessionManager`
API) is installed, an opt-in probe opens one session and prints bounded JSON
metadata only — never message, summary, or tool content:

```bash
OTTO_PI_INTEROP=1 node ./scripts/pi-session-interop.mjs /tmp/otto-session.jsonl
```

It exits 77 with a `SKIP` message when Pi is unavailable or the gate is unset,
and exits nonzero for an invalid session.

## Session JSONL reference

A session is an append-only **Pi v3 JSONL** file: one JSON object per line.
Distinguish three discriminators:

- **`type`** selects the top-level record, such as `message` or `custom`.
- **`message.role`** selects the message kind inside a `message` record.
- **`customType`** names an extension inside `custom` or `custom_message`.

A stored record is not necessarily a chat message, and a chat message is not
necessarily sent unchanged to the provider. Otto reconstructs the active path,
applies compaction and context edits, and handles internal metadata separately.
For storage paths, redaction and resume commands, see [Sessions](#sessions).

### Record envelope and top-level types

The first line is a `session` header with `version: 3`, `id`, `timestamp` and
`cwd`; a child or fork can also record `parentSession`. Subsequent entries carry
`type`, `id`, `parentId` and `timestamp`. `parentId` associates entries with the
active history path; file order alone is not a complete context reconstruction.
The tables below describe supported records, not a promise that every session
writes every kind. Field lists are representative, not full JSON schemas.

| `type` | Main payload | Meaning and context behavior |
| --- | --- | --- |
| `message` | `message.role`, `message.content` | Conversation, tool results or compatible special messages; interpreted by role. |
| `model_change` | `provider`, `modelId` | Historical model selection; not a chat message and does not override current startup selection on resume. |
| `thinking_level_change` | `thinkingLevel` | Historical reasoning-level selection, not a chat message. |
| `compaction` | `summary`, `firstKeptEntryId`, `tokensBefore`, optional `retainedTail`, `details`, `usage` | Local summary/checkpoint used to reconstruct bounded context. |
| `branch_summary` | `fromId`, `summary`, optional `details`, `usage` | Summary of a branch that can contribute context. |
| `custom` | `customType`, `data` | Extension state or metadata; `data` is not converted into a conversational message. Recognized types can affect restored state or provider context. |
| `custom_message` | `customType`, `content`, `display`, optional `details` | Custom context message. `display` is a presentation flag, not a guarantee that content is excluded from the model. |
| `context_edit` | `targetId`, `replacement` | Changes a target entry's future context contribution; `null` omits it, otherwise a content replacement is applied. Original history stays intact. |
| `label` | `targetId`, `label` | Entry annotation, not conversational content. |
| `session_info` | `name` | Session naming metadata, not conversational content. |

Unknown entry types retain their raw representation in the codec; this does not
mean Otto executes them or understands their semantics.

### Message roles and content blocks

Inside `type: "message"`, the codec supports these roles:

| `message.role` | Purpose |
| --- | --- |
| `user` | User input; `content` can be a string or a content-block array. |
| `assistant` | Model output; content-block array plus provider/model, usage and stop metadata. Tool calls are blocks in this message. |
| `toolResult` | Tool response; includes `toolCallId`, `toolName`, `content` and `isError`. |
| `bashExecution` | Pi-compatible shell-execution message with command/output and execution metadata; not the same wire shape as an assistant tool call. |
| `custom` | Pi-compatible custom context message. |
| `branchSummary` | Pi-compatible branch-summary message. |
| `compactionSummary` | Pi-compatible compaction-summary message. |

Content blocks use their own `type`: `text` (`text`), `image` (`data`,
`mimeType`), `thinking` (`thinking`) or `toolCall` (`id`, `name`, `arguments`).
For example, a tool call is **not** a top-level `type: "toolCall"` record:

```json
{"type":"message","id":"entry-example","parentId":null,"timestamp":"2026-11-07T00:00:00Z","message":{"role":"user","content":"Explain this project."}}
```

An assistant's `toolCall.id` matches the corresponding result's
`message.toolCallId`. Persisted tool arguments/results are sensitive history,
not an authorization grant to execute them again.

### Otto custom records

These records use `type: "custom"` with a `customType` and a `data` payload.
They serve different purposes. Their `data` is not rendered as a conversational
message, although recognized checkpoints can affect the provider context.

| `customType` | Payload and use |
| --- | --- |
| `otto.runtime` | Runtime metadata, including active provider, model and profile. |
| `otto.capabilities` | Tool names sent by the latest run; updates capability state. |
| `otto.turn` | Turn start/end, status and failure information; identifies interrupted turns. |
| `otto.operation` | Versioned operation lifecycle facts: `event`, `operationId`, attempt/tool identity, retry safety or terminal outcome. |
| `otto.provider_call` | Versioned provider-request timing, usage and retry facts; no prompt, tool-argument or tool-result text. |
| `otto.provider_recovery` | Provider recovery and partial-output details, distinct from a session compaction checkpoint. |
| `otto.plan` | Saved task checklist, restored as plan state. |
| `otto.input_submissions` | Append-only local TUI input intent/status events keyed by stable ID, with session/workspace, sanitized text and provenance; supports `/inputs` and draft-only `/recover <id>`, not automatic replay. |
| `otto.memory_recall` | IDs and revisions of memory rendered for a turn; no memory text. |
| `otto.remote_compaction` | Provider-owned encrypted context checkpoint; affects provider context, not ordinary transcript text. |
| `otto.fork` | Fork provenance; relates the new session to the source history. |
| `otto.local_command` | Human-only local command history, including command, parameters, status, summary and output. |
| `otto.task_spec` | Child task identity, description, model, context mode and optional agent definition. |
| `otto.task_result` | Child task terminal status and error information. |
| `otto.authorization` | Authorization review context: `trusted_user_messages`, `instructions`, `evidence_digest`, `policy_digest`; restored as authorization evidence, not ordinary model transcript context. |

`otto.authorization` is **not an approval decision or a full execution
checkpoint**. It preserves the original user evidence and applicable constraints
used by authorization setup. A remembered instruction, assistant summary or tool
result cannot turn itself into a new user authorization. Approval decisions and
application outcomes are separate; see [Unified approvals](safety-and-tools.md#unified-approvals).

`custom.data` is skipped by the conversational message converter, including for
unrecognized custom types. Recognized records can still affect internal state,
authorization review or provider-managed context. This differs from
`custom_message`, whose **content** can become a context message decorated with
`[Custom context: TYPE]`. Notification types such as `task_notification`,
`parent_message` and `capability_update` use their own presentation without that
generic decoration.

The storage sanitizer also recognizes `otto.hook.arguments`,
`otto.hook.result` and `otto.hook.provider_request` audit payload names. This is a recording policy, not a
promise that every installed runtime emits these records, and not a model
visibility rule.

### Compaction, process recovery and memory retraction

These are separate mechanisms:

- **Local compaction** appends a `compaction` summary/checkpoint. It changes the
  context projection without deleting original lines.
- **Remote compaction** appends `otto.remote_compaction` for provider-managed
  encrypted context, rather than a human-readable summary.
- **Process-loss recovery** uses turn/operation state and unresolved tool calls
  to continue an interrupted turn. It does not summarize history. A saved tool
  call is not permission to replay an effectful operation; see
  [Session lifecycle](#session-lifecycle) for recovery rules.
- **Memory retraction** changes memory availability and supplies retraction
  notices; it is not a deletion of the original user message, session log,
  authorization snapshot or old summary. A fact still present in the current
  conversation can be known independently of long-term recall. See
  [Retraction notices](memory-and-extensions.md#retraction-notices).

Session JSONL is sensitive plaintext. Do not treat metadata records as harmless:
custom authorization, command and hook payloads can contain user text or command
content. Do not manually rewrite a live session to hide a record; append-only
history, active-path relationships and recovery state must remain consistent.

### Source of truth

For exact version-specific validation and field definitions, see
[`pi.rs`](../../crates/otto-core/src/session/pi.rs), the
[entry codec](../../crates/otto-core/src/session/codec/entries.rs), the
[content codec](../../crates/otto-core/src/session/codec/content.rs), the
[context reducer](../../crates/otto-core/src/session/context.rs) and the
[POSIX session backend](../../crates/otto-session/src/).
The tables are a format-reading reference, not a second execution API. Records
from another Otto version may differ; inspect the matching version's writer and
reader before assigning semantics to an unfamiliar extension.

## Context compaction

Context compaction is configured in `[agent.compaction]` and, when needed,
with per-model context metadata.

Rules and defaults:

- `auto = true` is the default. With `auto = true`, Otto does three bounded
  automatic checks:
  - **Proactive compaction:** when the model window is known and the next
    request estimate is above `working_window - reserve_tokens`, Otto attempts
    one checkpoint before sending the provider request.
  - **Idle compaction:** when the last model response is at least 60 minutes
    old (the provider prompt cache has likely expired) and the next request
    estimate is above half of `working_window - reserve_tokens`, Otto attempts
    one checkpoint before sending the request. It shares the one-shot attempt
    with proactive compaction.
  - **Reactive overflow recovery:** when the provider returns a typed
    context-overflow error, Otto does one automatic compaction and retries once.
- The automatic paths are one-shot only; they never loop.
- When proactive compaction fails and the estimate is below
  `hard_input_window - reserve_tokens`, Otto emits a `compaction_warning` that
  names the cause and sends the original request. At or above that limit the
  turn fails.
- A provider that explicitly advertises Responses remote compaction receives
  the current context plus a `compaction_trigger`. Otto stores the returned
  encrypted compaction item unchanged and sends it only to the same provider;
  it is never displayed, logged, or treated as readable summary text. A
  provider without that capability uses Otto's local structured summary. Once
  a provider advertises support, authentication, transport, cancellation and
  malformed-response failures are surfaced rather than hidden by a second
  local request.
- For local compaction, reasoning the model returns with a summary is
  discarded; only the summary text is stored in the checkpoint.
- `reserve_tokens = 16384` and `keep_recent_tokens = 20000` are the defaults.
- `context_window` and `compaction_window` must be at least `4096` when set.
- `compaction_window` requires `context_window` and must not exceed it.
- Manual `/compact [focus]` works in both frontends even when `auto = false`.

The optional `focus` text is sanitized, bounded to 8 KiB, and appended only to
the hidden summary-system prompt.

What a checkpoint keeps:

- The model-written summary has an `## Observations` section. The summary
  prompt asks it to keep observations needed to continue, with their source
  (tool call, command, or user statement) and result, and to record user
  corrections as `user: ...`. It asks the model to merge duplicates, replace
  superseded observations with supported current results, and omit resolved
  transient errors and obsolete attempts, including those in a previous
  summary. Failures remain when their cause or correction still matters.
  The full session history remains append-only. A summary without the section
  is rejected. Otto checks that the section is present, not semantic relevance.
- The text of every summarized user message is appended to the summary
  verbatim, one JSON string per line, in a `<user-messages>` block. Otto builds
  this block itself, so the summary model cannot change or drop its lines. The
  block carries forward across later compactions. When it would exceed 16 KiB,
  the oldest messages are dropped. A message longer than 2,000 characters is
  cut and marked `[user message truncated for compaction]`.
- The text of every summarized `capability_update` message is appended the same
  way in a `<capability-updates>` block after `<user-messages>`. When it would
  exceed 16 KiB, the oldest notices are dropped. A notice longer than 8,000
  characters is cut and marked `[capability update truncated for compaction]`.
- The paths the summarized tool calls read and modified are appended in
  `<read-files>` and `<modified-files>` blocks.

### Model window metadata

Otto ships a static limit catalog for common GPT, o-series, and Claude model IDs
so it can size compaction conservatively.

- Listed full-size GPT-5.4/5.5/5.6 aliases use `context_window=1050000`,
  `hard_input_window=922000`, and `compaction_window=272000`.
- `gpt-5.4-mini`, `gpt-5.4-nano`, GPT-5/5.1/5.2 aliases, and `gpt-5.3-codex` use
  the 400K catalog family with a 272K working window.
- `gpt-5.3-codex-spark` is an exact 128000-context / 32000-output override;
  `*-chat-latest` aliases use their catalog chat values.
- GPT-4.1, GPT-4o, o1/o3/o4, and listed Claude aliases use the static catalog.
  A listed Claude model ID can come from the first-party Claude provider or an
  OpenAI-compatible endpoint; catalog discovery does not itself prove a model's
  context limits or capabilities.

If a model ID is unknown, proactive automation is disabled (no trustworthy local
window), but reactive one-shot recovery can still happen after a typed provider
overflow. For private deployments, set `context_window` and optionally
`compaction_window` on the selected model's entry
(`models."<model_id>" = { context_window = N, compaction_window = M }` in
`[providers.<name>]`).

## Headless mode

`--prompt` runs a single prompt without interaction and exits: `0` on success
or after a `SIGTERM` that moved a lease-managed session (see
[Continuing a session on another host](interactive-use.md#continuing-a-session-on-another-host)),
`1` on error, `130` on interrupt. The value is the prompt text, or `@PATH` to
read the prompt from a file (bounded to 1 MiB).

```bash
./otto --prompt "summarize TODOs in this repo"
./otto --prompt @prompt.txt --no-session
./otto --prompt "explain main.go" --thinking max --continue
```

`--prompt` cannot be combined with `--ui tui` or `--archive`. It can use
`--continue` or `--resume` to reopen history, or `--no-session` to keep history
in memory only. `--continue` and `--resume` are mutually exclusive, and neither
can be combined with `--no-session`.

Every turn of a `--prompt` run, including the wake turns that deliver
background task results, stops after
[`[agent].unattended_turn_timeout`](limits.md#turn-deadlines)
(default `30m`) and the run exits with `1`. Set it to `"0"` to remove the
limit.

---

Previous: [Getting started](getting-started.md) · [Documentation index](../README.md) · Next: [Safety and tools](safety-and-tools.md)

## Per-message input origin

Otto records source metadata for each new human input, independently of the
session's scheduling origin. Local TUI input is `source=tui`, `transport=local`;
line REPL and one-shot CLI input use `repl` and `one_shot`. Delivery is recorded
separately as `direct`, `steering`, or `queued`; delivery does not change source.
This is enabled by default and requires no configuration. The model receives a
runtime context label next to each input whose source was recorded, without
modifying or repeating the user's message body. It should use these labels rather
than repeatedly ask which frontend sent a message.

Attached TUI requests cross HTTP: the server confirms `source=http` and
`transport=http`, while `client_source=tui` is the terminal application's
**unverified client assertion**, not proof of a local terminal. ACP similarly
confirms `source=acp`, `transport=acp`; Otto Connect advertises the optional
`client_source=connector` claim. Relayed ACP uses HTTP transport and keeps the
application claim unverified. Origins never grant permissions, change instruction
priority, authenticate a human, or make user-written origin markers authoritative.
Task/tool notifications and agent followups are not human TUI messages.

Metadata follows the input's stable identity through durable queues, delivery,
history and resume. Compaction receives source labels associated with their
original inputs; a generated summary is not relabeled as having one input's
source. Old history and old queue entries without metadata remain **unknown**,
not inferred from the frontend that reopens the session. Local command receipts
remain separate from model context.

After upgrading, rebuild/reinstall and restart Otto and connectors as described
in Getting started. Existing request formats and session files remain readable;
old clients need not add metadata. New source labels apply to new inputs only.
