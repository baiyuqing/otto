# Slash command reference

[User manual](../user-manual.md)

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
  see [Session lifecycle](sessions.md#session-lifecycle).
- `/clear` is an alias for `/new`: it starts a fresh session, so the transcript,
  context counter, and per-session usage reset together.
- `/rename <name>` renames the current session. The new name is written as
  append-only session metadata and is shown in session lists. It is rejected
  while a turn is in flight.
- `/model` shows the current `provider/model_id` and effort. In the TUI, bare
  `/model` opens a picker that lists `provider/model_id` for every configured
  model table, grouped by provider. Type to filter that list: every
  space-separated word must occur in `provider/model_id`, ignoring case and
  treating `.` as `-` (`opus 5.6` finds `claude/claude-opus-5-6`), and
  `Backspace` edits the search. `Enter` continues to a reasoning-effort picker whose
  default selection is the current effective effort; `Enter` applies it for the
  process and `s` saves the selection as `default_model`
  ([selectors](getting-started.md#providers-and-models)). Resuming another session switches
  to that session's recorded model and reasoning effort
  ([sessions](sessions.md#session-lifecycle)). In the REPL, use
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
  connection and system prompt are rebuilt. `/new`, `/resume`, closing the
  session and exiting the process cancel its sub-agents and stop its MCP
  servers.
- `/thinking [LEVEL] [--save]` shows or changes the current reasoning effort.
  Use `unset` or `default` to omit the provider reasoning-effort field.
- `/compact [focus]` creates a manual context checkpoint, or reports
  `[context] no-op` when nothing can be compacted.
- `/sandbox` explains where ordinary Bash commands can read and write, the active
  network policy, and (when reported by the runtime) which command rules run
  outside Seatbelt. Inspecting it does not grant access or reload the file.
  `/sandbox reload` re-reads
  `[sandbox]` from the config file and applies it to the running process,
  printing the new state. It is rejected while a turn is in flight, and a
  rejected replacement leaves the previous sandbox in place. A warning that
  the previous sandbox failed to clean up means the **new** policy is active;
  it does not undo a saved change. `allow_env` and `driver`
  changes, and a sandbox that was unavailable at startup, still need a restart.
- `/sandbox` also lists each `read_paths` entry that is not below any denied
  path (`Sandbox read_paths <path>: not below any denied path; remove it from
  read_paths`) and each built-in denylist entry that contains a writable root
  (`Sandbox deny_read_paths <path>: contains a writable root; not applied`).
  See [the read denylist](shell-sandbox.md#a-sandboxed-command-reads-every-path-except-the-read-denylist).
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
  marked. To enter or leave [filtered mode](shell-sandbox.md), edit the config
  and restart instead. `/sandbox reload` applies rules within filtered mode.
- `/sandbox grants` lists the current session's network grants, saved exact
  destinations and active domain rules in the local TUI. To remove a grant,
  use `/sandbox revoke session api.example:443` or `/sandbox revoke always api.example:443`.
  The latter edits the configuration and reloads it. These commands are local
  TUI only. Removal affects future commands, not existing tunnels. A separate
  grant or matching domain rule can still allow the same destination.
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
  [classified class](shell-sandbox.md#classified-commands-wait-for-approval-inside-the-sandbox),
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
  deliberately, write `/sandbox exclude '<program> *'`.
  `/sandbox exclude 'git *'` is accepted, and it removes the protection
  described in
  [Git metadata is read-only](shell-sandbox.md#git-metadata-is-read-only-in-the-seatbelt-sandbox)
  for git commands.
- `/remember [--scope user|workspace] [--kind K] [--key K] <text>` sends the text
  to the configured [memory plugin](memory-and-extensions.md#plugin-memory-source)
  as an explicit human memory write and records a local command receipt. Without
  a memory source it fails with `memory is not available`.
- `/skill` opens the skill manager in the TUI; text frontends list the current
  session's available skills. `/skill <name>` displays one skill's description,
  location, contract-check status, and instructions, without executing it.
  `/skill set <name> enabled|disabled` saves its configured state. See
  [skills](extensions.md#skills) for management and restart behavior.
  `/skills` is not a command.
- `/mcp` shows every configured MCP server and its connection state.
  `/mcp login <server>` signs in to one HTTP server that uses OAuth. See
  [MCP servers](extensions.md#mcp-servers).
- `/login` runs the same ChatGPT sign-in flow as `otto login` without leaving
  the session, and reports `Restart Otto to use the new credentials`;
  `/login status` prints the sign-in state. On a non-`chatgpt` provider it
  answers that there is nothing to sign in to. `/logout` removes the stored
  credentials. See [ChatGPT subscription](getting-started.md#chatgpt-subscription).
- `/agents` lists sub-agent tasks recorded in `~/.otto/tasks.db` by every
  session of every Otto process on this machine, newest first, running or
  finished (see [Sub-agent task records](http-api.md#sub-agent-task-records)). The REPL
  prints the latest 50 as one line each: parent session, task id, agent,
  status, created time, and the description (or the start of the prompt). The
  TUI opens a panel; see TUI-only commands. `/task` lists, inspects, or cancels
  tasks in only the current session; `/tasks` remains accepted as a compatibility
  alias for the list.
- `/exit` exits when idle (REPL EOF also exits).

- `/permissions [manual|auto|yolo | policy on_request|never | reviewer user|auto_review]`
  shows the approval mode, policy, reviewer and revision, or changes them for
  the session. `/auto` is an alias. The modes are described in
  [Unified approvals](safety-and-tools.md#unified-approvals). In the REPL,
  `/approve <id> [feedback]`, `/deny <id> [feedback]` and `/withdraw <id>`
  decide or withdraw a pending approval request by ID, also while a turn is
  running, and `/stop` cancels the running turn.
- `/task` lists this session's sub-agent tasks. `/task <id|name>` shows one
  task's steps and result. `/task cancel <id|name>` cancels a queued or
  running task.
- `/timers` lists this session's outstanding timers. `/timers cancel <id>`
  cancels one.
- `/quit` is an alias for `/exit`.

In the local TUI, entering `/compact`, `/login`, `/mcp login`, or `/exit` while
an agent turn is active requests orderly cancellation first, then runs the
command after the turn driver finishes cleanup.

TUI-only commands:

- `/context` opens a centered panel that lists what a provider request contains:
  the system prompt parts (core instructions, capability guidance, environment,
  workspace instructions, skills and agents), built-in and MCP tool definitions, the compaction summary, the
  memory recall, and each message. The panel has two bases. The last sent
  request is the last ordinary request this session handed to the provider,
  after provider hooks and the redaction guard; its notice line shows the send
  time and estimated tokens, and its memory recall is the request-local memory
  message at its position in the request. If that message was rewritten, or an
  identical copy makes its origin ambiguous, it is not attributed to the memory section.
  The last sent request is shown first when a request has
  been sent. The next request is projected from the current session; it has no
  recall for the next turn yet, and it lists the previous turn's recall and
  [retraction notices](memory-and-extensions.md#retraction-notices) as a
  separate item without a position. After `/compact` the last sent request is
  still the one sent before the checkpoint, so compare its send time.
  The selected request's section-estimate total and statistical basis appear
  outside the selectable rows. Token numbers are estimates (about 3 bytes per
  token), not tokenizer counts or provider-reported usage. An opaque provider
  prefix makes the estimate partial. The report is taken when the panel opens.
  Grouped view presents one request-composition hierarchy: system prompt parts
  belong to prompt categories; built-in and MCP schemas belong to tool
  definitions; summaries, request-local memory and messages keep their own
  groups. Parent totals come from their children, rather than adding duplicate
  prompt aggregates or a second tool-cost ranking to the list.
  Prompt attribution preserves the unsplit prompt estimate (rounding is assigned
  in request order). If a provider hook replaces the prompt, unmatched content
  remains unattributed rather than guessed. Group rows indicate expansion;
  leaf rows open details explaining their role, estimate and original text or
  schema, or why content is unavailable. Request inspection and search can
  contain sensitive request data. This redesign applies to `/context`, not the
  F5 Session Inspector. No settings, credentials or new permissions are
  required. Reopen `/context` to refresh.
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

  Separate from the request-composition groups, excluded history shows the
  session messages on the active path whose text the next request does not
  contain. Its estimates are not added to the selected request's total and
  have no share of the request. `Enter`
  lists them with label, tokens and reason, and `Enter` on one opens its text.
  The reasons are: `replaced by the compaction summary`; `user message cut at
  2,000 characters in the summary` and `user message dropped from the summary
  (16 KiB cap)`, for a summarized user message that the summary's
  `<user-messages>` block carries cut or not at all; and `changed or left out
  by the request projection` (a context edit, or a message covered by a
  provider-held checkpoint, which Otto cannot read). A summarized user message whose full text is in the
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

- `/fork` opens a picker of the current session's prompts that start a turn,
  newest first. `Enter` writes a new session with the history before that
  prompt's turn, switches to it, and puts the prompt in the editor without
  sending it. See [Sessions](sessions.md#sessions). Without `--attach` it is rejected
  while a turn is in flight; in `--no-session` mode it reports that session
  persistence is disabled.
- `/queue <message>` submits the message as a separate turn that starts when
  the session is idle (see [Local input IDs and recovery](interactive-use.md#local-input-ids-and-recovery)).
- `/inputs` lists the local input IDs of the session with source, delivery and
  status. `/recover <id>` restores a saved input as a draft only. Neither is
  available with `--attach`.
- `/attach-image <path>` attaches a client-local PNG or JPEG in either TUI
  (see [Image input](interactive-use.md#image-input)).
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
