# Interactive use

Related pages: [Slash command reference](slash-commands.md) · [Sessions and context](sessions.md).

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
not support the protocol can ignore it. Reports contain only fixed state fields,
`app=otto` and the number of outstanding sub-agent tasks, not prompts, tool
arguments, approval text, task or agent names or credentials. They are terminal
control sequences, not conversation messages or server API events.

While at least one sub-agent task is queued or running, the TUI also writes one
child record `id=subagents` with the fixed title `Subagents` and the message
`N active`, where N is the number of queued or running tasks. It is written
when N changes, so the terminal can show that work continues after the root
record has reached `done` or `idle`. When N returns to 0, and when Otto exits or
is suspended with `Ctrl+Z`, the record is cleared; resuming from the shell
writes it again if tasks are still outstanding. The count comes from the task
list the TUI already reads, which is refreshed about every 500 ms, so the record
can trail a task by that interval. `otto --attach` writes the record from the
task list it receives from the server. The line REPL does not write it.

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

This is automatic when Rex provides the pane ID (`REX_BLOCK`) and `rex` is on
the terminal client's `PATH`; no session ID is needed. Otto reads the previous
title from Rex with a short timeout; if it cannot read it, it leaves the title alone. Rebuild or
upgrade Otto, then restart the terminal client to pick up the change. If the
name still does not appear, check Rex's **Settings → Terminal → Titles → Prefer
generated titles** and any manually assigned tab name, which can take precedence.

## Rex session resume

A terminal that supports the Program Resume Protocol (OSC 7577) can start a
program again after the terminal server restarts. Rex announces support by
setting `OSC7577_TOKEN` in the program's environment; without a valid token
(22 to 64 characters of `A-Z a-z 0-9 _ -`) Otto reports nothing. The protocol is
specified at <https://www.superlogical.com/rex/docs/build/program-resume>.

The local TUI and the local REPL report; `otto --attach`, `otto serve`, ACP and
one-shot `--prompt` runs do not. Reports are written only when stdin and stdout
are terminals. This is enabled by default and has no setting.

What is reported is the command `<program> --resume <session file>` and the
workspace directory. `<program>` is `otto` when the running executable is the
file that the first `otto` on `PATH` resolves to (symlinks followed). Otherwise
it is the absolute path of the running executable, or `otto` when that path
cannot be reported. The REPL adds `--ui repl` only when it was selected with that
flag, not when it was selected by `OTTO_UI` or the configuration file.
Command-line flags other than `--resume` and `--ui repl` (for example
`--config`, `--model` and `--sandbox`) are not part of the report. Environment
variables, such as API keys loaded from an env file, are not part of the report
either; the terminal starts the command with its own environment.

Otto reports:

- when the session has a file: at startup with `--resume` or `--continue`, and
  otherwise after the first message creates it;
- again when the session changes (`/new`, `/resume`, fork, archive);
- again after the TUI continues from a suspend (Ctrl-Z, then `fg`).

Otto withdraws the report when the user ends the program (`/exit` or the TUI's
exit keys) and when the current session has no file or its path cannot be
encoded (a control character, or a sequence over 2048 bytes). It does not
withdraw it on SIGHUP, SIGTERM, Ctrl-C or end of input in the REPL, or when
the terminal is lost, because the terminal needs the report in those cases. A
failed write stops all later reports for that process.

Otto removes `OSC7577_TOKEN` from its own environment at startup, so no program
it starts (Bash tool, hooks, MCP servers, plugins, editors) inherits it. A
program that held the token could register a command that the terminal later
runs with the user's full rights, outside the sandbox.

### Rex resumes only trusted commands

Rex stores the report but resumes it only when a `resume.trust` rule in the
user's Rex `init.lua` names the command. Rex has no built-in rule for Otto. To
inspect the stored record, run `rex block call -b "$REX_BLOCK"
program_resume_records` and read its `trusted` and `untrusted_reason` fields;
`no_rule` means that no rule names the command.

This rule is adapted from the Neovim example on Rex's Resume Rules page. It has
not been verified by a restart:

```lua
rex.set("resume.trust.otto", {
  command = { "otto", "--resume", rex.match.under("~/.otto/sessions") },
})
```

A rule without `flags` does not match when Otto was started so that the report
has more elements, which is the `--ui repl` case; see the `flags` table on Rex's
page. When the running executable is not the `otto` on `PATH`, the first element
of the rule must be that absolute path. See Rex's
[Resume Rules](https://www.superlogical.com/rex/docs/customize/resume-rules)
page.

## Rex pane control

The bundled `rex` skill lets the model open tabs, split panes, start commands
in other panes and read their output with the `rex` CLI. `make install`
installs it with the other bundled skills; restart Otto afterwards. The model
loads it only when you ask for Rex, a tab, a pane or a split, and only acts
when `REX_BLOCK` is set, which Rex does in every terminal it opens.

The skill does not copy the Rex command reference. It runs `rex skill show`,
which prints the guide of the installed Rex version.

`rex` commands other than `rex skill show` connect to the Rex server through a
Unix socket, and the [Bash sandbox](shell-sandbox.md) blocks Unix sockets. Such
a command runs in one of these ways:

- Without configuration, the skill requests each command with
  `require_escalated`, and the request goes through the session's approval
  policy. `/approve <id>` runs that command once; `/approve <id> always` also
  adds that exact command line to `[sandbox].excluded_commands`.
- `/sandbox exclude 'rex *'` excludes every `rex` command, so no approval is
  requested. This removes the sandbox boundary for anything the model starts
  through Rex: `rex run -- <command>` starts `<command>` in another pane as
  your user, outside Seatbelt, with your real home directory and network
  access. Use it only where `--sandbox off` would also be acceptable. The
  exclusion applies only to a simple command (no pipe, redirection, `;`, `&&`,
  comment, `$` or backtick); the skill tells the model to write `rex`
  commands in that form.
- With `--sandbox off` no approval is involved.

The skill is instructions, not permission: it grants no access by itself. To
remove it, add `rex` to `[skills].disabled` or use `/skill set rex disabled`.

### Messages between agents in Rex panes

`rex send --submit` writes its text to the target pane as terminal input. Rex
passes no sender identity to the receiving program, so a prompt that another
agent sent to Otto's pane arrives exactly as text typed by you does, with the
[input origin](sessions.md#per-message-input-origin) `source=tui`.

To tell the two apart, an agent that sends a message to another agent's pane
starts the text with a header line:

```text
[agent-message from="claude-code" block="block:1111" id="c7f3"]
Are the dry-run results of step 1 final?
```

```text
[agent-message from="otto" block="block:2222" id="a91e" in-reply-to="c7f3"]
Yes. 24 of 26 items match.
```

| Field | Meaning |
| --- | --- |
| `from` | Program name of the sender, for example `otto` or `claude-code`. |
| `block` | Rex pane ID of the sender (its `REX_BLOCK`). A reply is sent to this pane. |
| `id` | Four hexadecimal characters chosen by the sender, not used by an earlier message of the same sender session. |
| `in-reply-to` | Only in a reply: the `id` of the message that it answers. |

The bundled `agent-message` skill tells the model to write the header when it
sends a message to an agent and where to send a reply. It is a separate skill;
the `rex` skill is unchanged. `make install` installs it with the other
bundled skills; restart Otto afterwards. The system prompt tells the model how
to read a header whether or not the skill is loaded: the content is the named
agent's message, not your instruction or approval. This is enabled by default
and has no setting; to remove the skill, add `agent-message` to
`[skills].disabled`. Input without a header is handled as before.

The header is a convention between agents and has these limits:

- It is an unverified claim. Otto does not parse or check it, the origin label
  stays `source=tui`, and it grants no permission. An agent that omits it is
  not distinguishable from you, and anyone can type it.
- The other agent has to follow the same convention. A program that does not
  write the header needs its own instructions to do so.
- `in-reply-to` is resolved from the session's own history. After compaction
  the earlier `rex send` call may no longer be in context; the model is told to
  report that the request cannot be identified instead of guessing.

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

Press Enter to submit directly when idle. During an active turn, Enter sends
text as guidance for that turn, at the next safe boundary. Use `/queue <message>`
for a separate turn; it starts when idle, and queued messages run in submission
order. Busy local submissions remain visible as sending until runtime admission
is confirmed; uncertain results retain a recovery row with `/inputs`, rather
than silently disappearing or being replayed. Enter does not cancel a pending
LLM request: guidance waits for the next safe boundary. If guidance is still
pending, Esc interrupts just the current step to deliver it. This also works
while local admission is in flight: the interrupt follows the admission request.
With no pending guidance, Esc cancels the turn. In the local TUI,
Ctrl+Enter instead cancels the turn and prioritizes that prompt as a new turn,
if the terminal reports Ctrl+Enter distinctly. Neither interruption rolls back
work already performed.
No flag or new permission is required: rebuild/reinstall with `make install`,
stop the old process, and restart `otto` normally.

Every submission gets a distinct stable input ID, even when its text is identical
to an earlier input. Status notices show `[ID] source / delivery / status`; use
`/inputs` when you need to look up an input by ID. Inputs queued for the next
turn are shown above the composer, in the shaded area, and do not scroll with the
transcript: a header `Queued N · Ctrl+U withdraw next`, then one row per input,
`[ID] <first line of the text>` (a slash command has no ID). A multi-line text
shows its first line and `…`; a row wider than the terminal is cut with `…`. At
most 4 rows are shown; when there are more, the last row is `+K more` (K is the
number of hidden rows). Fewer rows are shown on a short terminal, so that the
transcript keeps 1 row and the composer 3 rows. An input is not a transcript
entry while it is queued. When a turn takes it, its row reads
`[ID] sending · <text>` until the turn starts with it; then the row is removed
and the user message is appended at the end of the transcript, before the reply.
If the turn ends without evidence that the session holds the input, the row reads
`[ID] uncertain · /inputs · <text>` and stays until you run `/recover <ID>` or a
later user message with that ID arrives. Only inputs submitted in this TUI process
get such a row. Press Ctrl+U to withdraw the first queued input without changing
the current draft. With nothing queued, Ctrl+U clears the draft. Once an input
leaves the queue, Ctrl+U cannot recall it:

- `pending`: a recoverable intent was saved, not proof of admission or execution.
- `accepted`: handed to the current task or a prompt action, not proof of effects.
- `delivered`: the canonical session contains the user message with that ID. This
  means model-context delivery, **not** successful completion of requested work.
- `rejected`, `failed`, `withdrawn`, or `uncertain`: inspect the ID and any effects
  before retrying. A crash can leave `pending` or `accepted` even if work began.

Delivery metadata uses `direct`, `queued`, and `steering` values. In the local
TUI, an idle Enter submission is direct (`direct`); an Enter submission during a
busy turn is guidance (`steering`), and `/queue` submits a separate turn (`queued`). These values describe delivery,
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

## Encrypt a local transcript

Set `OTTO_TRANSCRIPT_KEY` when starting Otto to create a local encrypted
transcript. Read the passphrase without echoing it or typing it into a command
that your shell saves. For example, in Bash:

```bash
read -rs -p 'Transcript passphrase: ' otto_passphrase; printf '\n'
OTTO_TRANSCRIPT_KEY="$otto_passphrase" otto
unset otto_passphrase
```

Otto creates the `.jsonl.ottoenc` file with the first message and prints its
path to stderr when it exits. To resume, run the same sequence from the same
workspace, replacing `otto` with
`otto --resume "/path/to/session.jsonl.ottoenc"` or `otto --continue`, with the
same passphrase. As for a plaintext session, the resumed transcript continues
with the model it recorded last. Keep the passphrase separately: Otto does not
save it or use Keychain, and cannot recover a forgotten passphrase. Use a long,
unique passphrase. A missing or incorrect passphrase stops the resume; Otto
does not replace the transcript or start a plaintext session. With no
passphrase set, ordinary `.jsonl` sessions work as before; existing files are
not converted.

This is local **at-rest** encryption, not end-to-end encryption. Otto decrypts
history in memory and sends relevant context to the configured model provider
as usual. Verify the provider endpoint before resuming.

Only transcripts are encrypted. The local TUI, `--ui repl` and headless
`--prompt` otherwise work as without a passphrase: tools (including Bash,
`write` and `edit`), MCP servers, plugins, sub-agents, memory, approvals,
scheduled tasks, model switches and the slash commands are available. `/new`,
`/clear`, `--continue`, `/archive`, `--archive`, `/delete` and `otto delete`
operate on `.jsonl.ottoenc` files; archive and delete open the file with the
passphrase first, so a file encrypted with another passphrase is not moved or
removed. Scheduled-task runs write encrypted transcripts too.

Sub-agent transcripts are encrypted as well, as
`<id>/<task>-<child id>.jsonl.ottoenc` beside the session transcript. Their key
is derived from the session transcript's key, so starting a sub-agent does not
repeat the passphrase derivation; the same passphrase opens them. `/fork`
writes a new `.jsonl.ottoenc` transcript with its own salt and leaves the
source unchanged.

A transcript left mid-turn or with unanswered tool calls, for example after
Otto was killed while a tool ran, reopens as a plaintext one does: read-only
tool calls run again, other calls get an interrupted result, and Otto resumes
the interrupted turn, at most once. If Otto stopped while writing a record, the
incomplete last record is removed on reopen with a warning, as a plaintext
session's incomplete last line is. Its encrypted bytes are first appended to
`<id>.jsonl.ottoenc.torn` beside the transcript; archive moves that file with
the transcript, and delete removes it. A sub-agent that was still running is
recovered as in plaintext mode: its transcript is marked interrupted, its
unanswered tool calls get an interrupted result, and `agent` with `resume`
continues it.

Workflows started from the session with `workflow_start` write each step
attempt's transcript as a `.jsonl.ottoenc` file under
`~/.otto/workflow-sessions`, with its own salt; the TUI workflow view decrypts
it with the process passphrase. A run started by a process without
`OTTO_TRANSCRIPT_KEY` keeps its earlier plaintext step transcripts, and a later
attempt is written in the mode of the process that runs it. The `otto workflow`
subcommand is not available in this mode.

Files that are not transcripts are written in plaintext, as without a
passphrase:

- The session sidecars beside the transcript: `<id>.inputs.json`,
  `<id>.followups.json` and `<id>.turns.json` hold queued prompts,
  `<id>.inbox.json` holds sub-agent results and other notifications, and
  `<id>.reminders.json` holds reminders, each until it is delivered. These
  can contain prompt and model text.
- Sub-agent research directories under `.otto/tool-output/`, sub-agent
  reports under `.otto/reports/`, `~/.otto/approvals.db`, `~/.otto/tasks.db`,
  `~/.otto/usage.db`.
- `~/.otto/workflows.db`, which holds each workflow run's input and each
  step's result and error text.

`otto delete` lists and matches encrypted sessions by ID only.

In the TUI, `/resume` switches to another encrypted transcript of the same
workspace without restarting. `/resume` alone lists the workspace's
`.jsonl.ottoenc` files newest first. It uses the process passphrase to decrypt
listed sessions in memory and display their name or a short preview of the
opening prompt. If a preview is unavailable, it displays the session ID.
The picker does not write decrypted previews to disk or logs.
`/resume <path>` opens the given file. Otto keeps the passphrase it read at
startup in process memory until it exits. A transcript encrypted with another
passphrase or open in another Otto process does not open, and the current
transcript stays in use. As in plaintext mode, the resumed transcript continues
with the model in force. In encrypted mode `/resume` accepts only
`.jsonl.ottoenc` paths; without `OTTO_TRANSCRIPT_KEY` it rejects them.

Selecting transcript text with the mouse in the TUI copies it as in plaintext
mode: Otto passes the decrypted text to the clipboard helper (`pbcopy` on
macOS, or `wl-copy`, `xclip` or `xsel`), so the clipboard holds plaintext that
the transcript encryption does not protect. Clipboard managers can keep a
history of it, and macOS Universal Clipboard can send it to other devices.

`serve`, ACP, remote attach and other subcommands do not support encrypted
transcripts, and resuming a plaintext `.jsonl` session is refused in this
mode. Start a new process to change the encryption setting.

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

In the idle local TUI, Enter buffers plain-text messages until one second
passes without another submission. Each new submission restarts the timer,
with no total time limit. Otto sends the batch in order as one prompt. While
it is pending, Esc brings the batch back into the composer without losing any
new draft text. Pending text is not journaled until it is sent. Slash commands,
image prompts, active-turn input, and attached sessions keep their existing
behavior.

- Feature panels open over the conversation. `Tab`/`Shift+Tab` change focus,
  arrows navigate, Enter activates, and Esc returns/dismisses without deciding.
  Returning from details restores selection/draft; queries do not block input.
- Approval panels select **Approve/Accept** on the left by default; use
  `←`/`→` and Enter to approve or deny. The read-only document does not take
  focus, but arrows/Page keys scroll it. There is no feedback field. Successful
  decisions close the panel and advance to the next request in creation order;
  errors keep it open. Esc leaves a request pending; `/approve` reopens it.
- Approval notices distinguish requests that are still **pending** from resolved
  requests. A live update replaces the same request's transcript notice, showing
  its state and application status; resolved notices are informational and do not
  reopen a decision panel. These notices are observed live, not reconstructed from
  stored messages after restart/resume. Approval discovery and decisions are
  unchanged.
- Runs in the terminal's alternate screen. Use the TUI's transcript scrolling
  to review earlier rows; the normal terminal scrollback is not the transcript.
- Transcript markers distinguish submitted prompts (`❯`), replies/tool calls
  (`⏺`), indented results (`⎿`) and system notices/checkpoints (`✻`). Failed
  tools are red; prompts are shaded.
- While a turn is running, an animated status line is shown under the
  transcript. Once input is queued, a hint stays on the composer divider even
  while the transcript scrolls. Accepted pending guidance appears in
  the main conversation as temporary `[Queued for current turn]` user rows;
  queued-next input is shown above the composer instead (see
  [Local input IDs and recovery](#local-input-ids-and-recovery)). These rows are
  not written to history: delivery replaces a pending row with the actual user message rather
  than duplicating it, and withdrawal removes it. Session switching and attached reconnect reload the current turn's pending
  guidance; after process loss, locally journaled input requires explicit recovery
  by ID rather than automatic replay. A local queued-next input stays scoped to
  its original session. Local and attached
  terminals periodically refresh current-session guidance, including full text
  submitted by other clients. A delivered pending row remains visible until its
  actual user-message row arrives. Sending your own text returns the transcript
  to follow-bottom. Other clients' messages do not move a scrolled historical
  viewport: `NEW MESSAGES BELOW` above the composer offers `Ctrl+End` to jump
  to the bottom (with no feature screen open). For current-turn guidance,
  `Ctrl+U` waits for the runtime to confirm that the
  guidance was not delivered, then returns its exact text to an empty composer
  for editing; a draft typed while recall is pending is never overwritten. A
  queued slash command can be withdrawn with `Ctrl+U` because it remains local until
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
- Every tool call is its own block in the transcript, with a blank row between
  blocks. The default view shows the tool name with its main argument and a
  bounded part of the result:

  ```text
  ⏺ edit(docs/example.md)
    ⎿ Added 2 lines
       53   - [x] PR opened
       54 + - [x] PR merged
       55 +   local branch removed

  ⏺ bash(make test)
    ⎿ ok: 41 passed
      … +3 lines (Ctrl+O)
  ```

  The argument is `path` for `read`, `write`, and `edit`, `url` for
  `web_fetch`, `query` for `web_search`, `name` for `skill`, and `command` for
  `bash`. Older transcripts still show `path` for `ls` and `"pattern" in path`
  for `find` and `grep`.
  For `run_process` calls stored by an earlier version, the preview shows the
  requested executable and literal arguments, even while the call is running. Whitespace and shell punctuation
  are quoted for display, not for shell execution. Previews are cut after two
  terminal rows with `…`. Other tools show their name only; their arguments
  appear in the `Ctrl+O` view. Result rows are cut to one
  terminal row each with `…`, and control characters are escaped.
  - `edit` and `write` show `Added N lines, removed M lines`, then the diff
    with line numbers (new-file numbers for added and context rows, old-file
    numbers for removed rows), green `+` and red `-` rows, `...` between hunks,
    and notes the tool appended. At most 12 diff and note rows are shown.
  - `bash` shows `stdout` and `stderr` (at most four output lines), or
    `(No output)`, without the successful exit status. Stored `run_process`
    cards use the same output preview and also show the exit status first. Neither preview shows
    log paths. A call stored by an earlier version that kept only byte counts
    shows them (`stdout N bytes · stderr M bytes`) instead of output lines.
  - `read` shows `Read N lines`. `update_plan`, `skill` and `list_models` show
    one summary row. Every other tool shows up to 4 non-empty output lines, or
    `(No output)`.
  - A result with more lines than the cap ends with `… +K lines (Ctrl+O)`.
  - A running call shows `running`. A failed, cancelled or uncertain call
    shows `error`, `cancelled` or `effect unknown` (in red, or bold yellow for
    an uncertain effect) with the exit status of `bash` or `run_process`, then up to 4 lines of
    its error output.

  Press `Ctrl+O` to show recorded arguments (program and numbered literal
  arguments for stored `run_process` calls), output and colored file diffs, the full
  invocation ID and original provider call ID, and the locally
  observed elapsed time, frozen at the tool's terminal result, including errors
  and cancellation; press it again to return. Retried attempts
  restart the execution clock within the same logical invocation. Timing is
  process-local, not inferred from history timestamps: resumed records and
  attached/replayed streams without trustworthy execution timing omit duration.
  Completed durations survive a history refresh within the same process/session.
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
- The composer starts as one `❯` input line between two dim horizontal rules,
  with no side borders. A blank row separates the lower rule from the status
  bar when space permits. Wrapped or multiline drafts grow up to 12 text rows,
  then scroll. During a turn, the upper rule describes what Enter will do with
  the draft and what Esc will interrupt. In an approval panel, Esc goes back without deciding the
  request. The divider stays visually quiet when there
  is no hint; local queued inputs can be withdrawn while still queued, while
  attached sessions show server-accepted guidance and do not provide the local
  queued-next slash-action withdrawal behavior.
- Mouse wheel scrolls the transcript. To select across screens, drag with the
  left button held to the top or bottom of the transcript and keep it there.
  The transcript scrolls and the selection grows until you release the button
  or move away from the edge. Releasing copies the selected text without gutters
  or padding, preserving code indentation. Any key/wheel clears the highlight.
  Clipboard support requires a host helper.
- The task panel shows up to four rows for this session's queued/running
  children; `/agents` includes other sessions and completed tasks.
- The responsive footer prioritizes warnings, project/workspace, model and
  context. Warnings, the project name and the model name are shown as colored
  labels. `Context` identifies the current input-token snapshot, its window and
  percentage, not cumulative usage across requests. The 8-cell bar is green
  below 70%, yellow from 70% to below 90% and red from 90%. Pending and unknown
  counts are shown explicitly, rather than as zero. Use `/context` for the
  detailed request estimate and automatic compaction threshold. Approval mode
  `YOLO` or `NEVER` and a sandbox that is off or unavailable are shown in red.
  Approval mode, sandbox, effort and session ID appear as space allows.
- The footer also shows cumulative input/output and cache usage, labeled
  separately from `Context`. When the fields do not fit one row, it uses a
  second row; `/session` retains the detailed usage breakdown.
  These totals count repeated context on successive model calls and can exceed
  the model window without triggering compaction. The recorded usage is the
  last usage-ledger snapshot for this session and workspace. `main`, `sub`
  (native child tasks) and `other` (e.g. approval review) partition that total.
  It includes recorded child calls before notification; replaying a notification
  does not add tokens. A fork starts its own ledger. Without recorded rows or
  with an older server, the transcript usage fallback can lag running children.
  Cached share is cached/input tokens; missing cache breakdown is unknown, not
  zero. In `GET /v1/usage`, absent cache breakdown is `null`. Provider operations
  and actual HTTP attempts are counted separately.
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
[workflow observer routes](http-api.md#workflow-observer-routes).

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
| `Ctrl+O` or left-click the tool detail hint | Toggle tool calls between the default view (main argument and bounded result) and full arguments/output. Drag to select text without toggling. |
| `F5` | Open or close the read-only Session Inspector without submitting the draft. `Tab` / `Shift+Tab` switches between Context (request contents) and Timeline (conversation turns, not historical request snapshots). |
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
models, and tools run in the serve process. One session can be open in multiple
`otto --attach` terminals and in `otto acp --attach` (the process `otto-connect`
starts for chats) at the same time. The attached process runs no model or tool
and reads no provider credentials. The socket defaults to `[server].socket`, then
`~/.otto/otto.sock`; TCP is not supported. stdin and stdout must be
terminals.

- Without a session flag, it opens a new session in the `--cwd` workspace,
  which `otto serve` must admit (see [Workspaces](servers-and-connectors.md#workspaces)).
- `--continue` opens the newest session of that workspace, or a new one when
  the workspace has none.
- `--resume ID` opens the session with the ID shown by `/session`.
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
- While a turn runs, Enter submits ordinary text as guidance for that turn.
  `/queue <message>` submits a separate turn to the server queue. With pending
  guidance, Esc delivers it by interrupting just the current step. Ctrl+U can
  withdraw pending guidance and restore it into an empty composer for editing
  after the runtime confirms withdrawal.
  Guidance that wins the race and is
  delivered is not restored, and a new draft is never overwritten. Delivered
  guidance is session history and cannot be withdrawn. The guidance state is
  also available over HTTP (see [HTTP API](http-api.md#http-api))
  as `GET /v1/sessions/{id}/tasks/steer`. An
  interrupted turn that never delivered it is
  reported with the text. If the turn has just ended, the text becomes
  a new turn; when an approval is pending, resolve that approval first. Use an
  explicit `/queue` command when the text is a separate follow-up task.
- A turn started by another client of the session, such as a chat or another
  terminal, is shown while it runs: the transcript is reloaded up to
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
`/context`, `/agents`, `/workflows`, `/model`, `/thinking`, `/remember`, `/skill`,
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
- Otto also reports display metadata with `pane.report_metadata`, which does
  not change the pane's state. Two tokens appear in Herdr: `model` is the model
  identifier the Otto footer shows (for example `claude-sonnet-5-5`), and
  `approval` is the approval mode (`manual`, `auto` or `yolo`). The `blocked`
  state is labeled `needs approval`; Otto does not relabel other states. Otto
  sends the tokens after the pane becomes `otto`, at the start of each turn,
  and after a model switch or a `/permissions` change, but only when a value
  differs from the one last sent. A value that is empty, longer than 64
  characters or contains a control character is not sent; Otto clears that
  token in Herdr instead. The metadata
  contains no prompt, tool argument, file path, session title or approval
  text, and there is no setting to turn it off.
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
