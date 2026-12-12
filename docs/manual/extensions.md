# Skills and extensions

[User manual](../user-manual.md)

## Skills

Skills are directories containing `SKILL.md` (YAML frontmatter plus Markdown)
in the Agent Skills format. `make install` installs bundled skills globally.
The checkout bundles `sandbox-setup` for sandbox recovery,
`rust-best-practices` for repository-aware Rust implementation and review,
`rex` for [controlling the Rex terminal](interactive-use.md#rex-pane-control)
that Otto runs in, and `agent-message` for
[messages between agents in Rex panes](interactive-use.md#messages-between-agents-in-rex-panes).

```toml
[skills]
enabled = true
typesafe_skill_check = true
paths = ["~/.otto/skills", ".otto/skills"]
disabled = []
```

Later roots win name conflicts. Names equal directory names (`a-z`, digits,
hyphen; 1..64 chars), descriptions are 1..1024 chars. Invalid skills warn and
are skipped. Existing roots become Seatbelt read paths at startup; restart
after installing new roots. Skill file reads remain canonical-path confined.

Use `/skill` to browse, `/skill <name>` for details, and `/skill set <name>
enabled|disabled` to maintain the disabled list. TUI Space toggles, Enter shows
details, Esc returns. Disabled skills remain on disk but disappear from model
listing, tool loading and skill-derived agents after restart.

The model loads instructions/support files with `skill`. The prompt listing is
bounded to 8 KiB, progressively shortening entries before omitting names; stderr
warns about omissions. A listed skill is instructions, not permission.

Optional paired `input`/`output` frontmatter (each 1..1024 chars) declares a
contract and registers a skill-derived agent, marked `exec="agent"`. Invalid
pairs warn and are ignored without disabling the skill. Delegation gives fresh
context and returns only results; inline loading remains available. Skills
cannot choose extra tools/model/write authority. Explicit same-name `AGENT.md`
wins; disabled agents prevent registration.

### Automatic contract check

When skills/checking are enabled and `TYPESAFE_API_KEY` is nonempty, the first
delegation to each contract skill version sends full `SKILL.md`, including
frontmatter, to `https://api.typesafe.ai` to review self-containment/contract
quality. Locally flagged patterns are judged without sending. Append-only
results in `~/.otto/skill-checks.db` appear in skill details. Disable with
`[skills].typesafe_skill_check = false`; without the key or when disabled,
nothing is sent and the database is not opened. Treat this as external data
sharing, not a safety guarantee or approval grant.

## MCP servers

MCP connects local **unsandboxed stdio processes** or Streamable HTTP servers.
Inspect and trust executables/destinations before connecting. Project executable
authority is separately granted with `otto trust DIR --executables`; admission
alone is insufficient. Store credential bindings, not literal secrets:

```bash
otto mcp add docs --transport http --url https://mcp.example.com/mcp \
  --header 'Authorization=Bearer ${DOCS_MCP_TOKEN}'
otto mcp add local --transport stdio --command python3 --arg /trusted/server.py
otto mcp list
otto mcp disable local
otto mcp enable local
otto mcp remove local
```

`--env KEY=ENVVAR` stores `KEY = "${ENVVAR}"`, not its current value. Commands
write the user source; restart to apply changes. OAuth HTTP servers use
`--auth oauth`, then `otto mcp login <server>` (or `/mcp login <server>`) and
restart; logout removes the stored token.

```toml
[mcp]
enabled = true
call_timeout_secs = 60
connect_timeout_secs = 20

[mcp.servers.docs]
transport = "http"
url = "https://mcp.example.com/mcp"
headers = { Authorization = "Bearer ${DOCS_MCP_TOKEN}" }

[mcp.servers.local]
transport = "stdio"
command = "python3"
args = ["/trusted/server.py"]
cwd = "."
env = { ACCESS_TOKEN = "${SERVICE_TOKEN}" }
```

Names match `^[A-Za-z0-9_-]{1,32}$`. `${VAR}`/`${VAR:-default}` expand at
startup in env/headers/URL/command/args/cwd; unset without default fails. Only
env/header substitutions are registered as secrets. Their redaction limits are
64 values, 8 KiB each, 16 KiB total; exceeding these fails that server. Stdio
inherits only configured env plus `PATH`, `HOME`, `TMPDIR`, `LANG`, `TERM` and
runs outside Seatbelt. OAuth tokens live in `~/.otto/auth/mcp/<server>.json`.

`/mcp` shows connecting/connected/disabled/needs-login/failed states and protocol
era. Terminal startup is usable before connections finish; router tools swap
between turns after all settle. Headless/server startup connects before the
first turn. One failed server does not remove other tools. Connection outcomes
and name deduplication apply in config order, not completion order.

Models search `mcp_search_tools`, then call `mcp_call_tool` with the returned
full `mcp__<server>__<tool>` name; schemas are lazy, not all injected into context.
Tool-name invalid bytes become underscores; names over 64 bytes or collisions
are skipped with warnings. Calls use normal authorization. Text resources are
returned; binary image/audio/resources become placeholders, not embeddings.
Call timeout cancels on the server but cannot prove external effects did not
occur. Diagnose failures with `/mcp` and [Troubleshooting](troubleshooting.md).

## Plugin packages

Plugins package Skills/MCP using Agent Plugins 1.0, with limited
`.claude-plugin/plugin.json`/`.codex-plugin/plugin.json` adapters. No installed
packages means no added capability. A portable package contains `plugin.json`,
`skills/<name>/SKILL.md`, optional `mcp.json`, and its server/scripts. A runnable
[hook demo](../../examples/plugins/hook-demo/README.md) covers extension commands;
the [TokenEconomizer bridge](../../examples/plugins/tokeneconomizer/README.md)
runs an external hook host from a package.

Claude Code hooks in `claude` and `codex` packages are not supported. Such a
package still loads its skills and MCP servers, and Otto ignores the hooks
(`hooks/hooks.json` and the manifest `hooks` field) and reports one warning for
the package, `plugin <name>: Claude Code hooks are not supported and were
ignored`, in the `diagnostics` of `otto plugin inspect` and in the plugin load
warnings. Use `dev.otto` command hooks
instead.

```bash
otto plugin install ./my-plugin
otto plugin install https://github.com/example/my-plugin.git --rev <full-commit-id>
otto plugin list
otto plugin inspect my-plugin
otto plugin trust my-plugin
otto plugin disable my-plugin
otto plugin enable my-plugin
otto plugin revoke my-plugin
otto plugin remove my-plugin
```

Command handlers require their interpreters/dependencies. Installation never runs npm/pip scripts. Git sources
require full commit IDs, not tags/branches. Installer
subprocesses exclude hooks, submodules, global/system filters/config and injected
Git config overrides; SSH agent/configured askpass authentication is available.
URLs with passwords, HTTPS usernames, query or fragment are rejected.

Installation snapshots content in `~/.otto/plugins/packages/`. Skills activate
without executable trust; MCP/hooks/tools require **explicit digest-bound
trust**. Inspect before trusting. Changes, including executable modes, require
reinstall/retrust. MCP stdio remains unsandboxed; HTTP trust authorizes the
connection. Remote servers use `streamable-http`, HTTPS except loopback;
legacy HTTP+SSE is unsupported.

Enable/disable applies at next runner build (normally new session/restart).
Bash can read plugin snapshots on macOS because `~/.otto/plugins` is not on the
[sandbox read denylist](shell-sandbox.md#a-sandboxed-command-reads-every-path-except-the-read-denylist).
Revoke/remove immediately blocks subsequent MCP/command use and closes servers;
it does not undo effects. Removal retains snapshots and
`~/.otto/plugins/data/<name>/`; no automatic garbage collection exists. Replace
a name by removing then installing. Skills appear as `package:skill`; inspect
shows bounded internal MCP IDs.

## Hooks and custom tools

Installed `plugin.json` uses `extensions.dev.otto` version 1 for hooks, tools
and a [memory command](memory-and-extensions.md#memory-command-protocol):

```json
{
  "name": "demo",
  "version": "1.0.0",
  "extensions": {
    "dev.otto": {
      "version": 1,
      "hooks": {
        "before_tool": [{"matcher": ["bash"], "command": ["python3", "${PLUGIN_ROOT}/check.py"], "timeout": "10s"}]
      },
      "tools": [{
        "name": "inspect",
        "description": "Inspect project metadata",
        "command": ["python3", "${PLUGIN_ROOT}/inspect.py"],
        "input_schema": {"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}
      }]
    }
  }
}
```

Commands are argv arrays, not implicit shells. `${PLUGIN_ROOT}`/`${PLUGIN_DATA}`
refer to the snapshot/data directory. Commands start in the workspace through
the current sandbox/filtered env, without new filesystem grants. A package's
commands also receive `PLUGIN_ROOT` and `PLUGIN_DATA` as environment variables
(standalone hooks do not) and the variables bound to that package name in user
or managed configuration:

```toml
[plugins.bindings.demo]
env = { DEMO_TOKEN = "${DEMO_TOKEN}" }
```

Values use the MCP binding template rules and literal credentials are
rejected. A package key accepts only `env`; `headers`, `auth` and OAuth fields
are MCP-only (`plugin:server` keys). Bound values are redacted from hook
input/output and model-visible text. Bash, standalone hooks and other packages
do not receive them. An unresolvable package binding fails the runner build.
Only explicit sandbox `off` is unconfined; Linux requires that choice to run
commands. Hooks cannot request elevation or grant authorization. Untrusted
packages omit commands with a diagnostic. Enable/disable affects new runners;
revoke/remove blocks existing snapshots without replaying effects.

Standalone user/trusted-project hooks use TOML:

```toml
[[hooks.before_tool]]
matcher = ["bash"]
command = ["python3", ".otto/hooks/check.py"]
timeout = "10s"
```

Project hooks/files require content-bound `otto trust DIR --executables`.
Referenced workspace files are snapshotted; changes require rebuilding the
runner and renewed trust when applicable. Higher config layers replace an
event's array. Standalone hooks run first, then packages sorted by name, each
in declaration order. Native CLI/TUI/HTTP/ACP, children and compaction share
this path. Matchers use exact tool names or one `*`; omission matches all.
MCP matching uses selected remote names; router arguments stay `{tool, arguments}`.

### Hook protocol v1

Each command receives one stdin JSON object followed by EOF:

```json
{"version":1,"event":"before_tool","workspace":"/project","headless":false,"session":{"session_id":"s1","parent_session_id":null,"task_id":"","mode":"new","history_path":"/home/u/.otto/sessions/<key>/s1.jsonl"},"data":{"turn_id":"op_1","tool":"bash","tool_call_id":"call1","operation_id":"op_1","attempt":1,"arguments":{"command":"git status"}}}
```

Ignore unknown input fields. Session metadata identifies child ownership;
standalone session/compaction events have empty turn IDs. `session_start` runs
once at first runner installation, not every rebuild. `session_end` is once on
graceful close, not guaranteed on crash. Closing cancels startup commands and
refuses late hooks; asynchronous shutdown awaits bounded cleanup.

| Event | Data beyond turn ID | Accepted response fields |
| --- | --- | --- |
| `session_start` | Session metadata | `decision`, `reason`, `context`, `notice` |
| `before_prompt` | `prompt`, `followup`, `has_image` | `decision`, `reason`, `context`, `notice` |
| `before_provider_call` | `operation_id`, `model`, `system_prompt`, `messages` or `request_omitted`, `tools` | `decision`, `reason`, `context`, `system_prompt`, `edits`, `notice` |
| `after_provider_call` | `operation_id`, `outcome`, `error`, `usage`, `duration_ms`, `attempts`, response `message` | `notice` |
| `before_tool` | Identity/arguments above | `decision`, `reason`, `arguments`, `notice` |
| `after_tool` | Identity/arguments, `content`, `is_error`, typed `outcome` | `content`, `notice` |
| `before_compaction` | `reason`, `focus` | `decision`, `reason`, `context` retention hint, `notice` |
| `after_compaction` | Committed `checkpoint_id`, `reason` | `notice` |
| `turn_end` | `status`: `success`, `error`, `cancelled`; optional error/stop reason; `turn` or `turn_omitted` | `notice` |
| `session_end` | Session metadata | `notice` |

`session.history_path` is the session file path read at each call. It is empty
while a lazily created session has no file, as in the `session_start` of a new
session. `headless` is true for `otto --prompt` runs only. `notice` is shown to
the user as a notification and is never sent to the model. The notices of
several hooks for one event are joined with newlines, and a denying hook's
notice is kept with the earlier ones. A `session_end` notice is not displayed
because that event has no output sink.

Exit zero and emit one JSON object, or no stdout for no-op; diagnostics go to
stderr. Unknown/unsupported response fields and malformed JSON fail. `decision`
is allow/deny; omitted means continue. `arguments` replaces the entire object,
not outer tool name, before validation/child ownership/authorization. Rewrites
are audited as append-only `otto.hook.arguments`. `content` replaces the
result text for the model, the session transcript and the frontend. The
replacement is the whole result, and a tool's own transcript text is
dropped. The original transcript text is
audited as `otto.hook.result`, and error/effect certainty stays unchanged.
Context is labeled untrusted.
Later hooks see earlier rewrites.

Before-hook failure/denial/timeout stops dispatch (`NotStarted`); no `after_tool`
runs for refused tools. After-hook failure warns and preserves actual results;
remaining after hooks still run. After-compaction requires a committed
checkpoint. Failure/cancellation still invokes bounded `turn_end`.

`turn_end` data carries `turn.messages`: the messages appended during the run,
in order, including messages a compaction in the same run removed from the
model context. Each message has `role` (`user`, `assistant`, `tool`,
`context`) and `blocks`:

```json
{"turn":{"messages":[{"role":"user","blocks":[{"type":"text","text":"fix the test"}]},{"role":"assistant","blocks":[{"type":"tool_call","id":"call1","name":"bash","arguments":{"command":"cargo test"}}]},{"role":"tool","blocks":[{"type":"tool_result","id":"call1","name":"bash","text":"ok","is_error":false}]}]}}
```

Image and reasoning blocks are omitted. When the complete input would exceed
1 MiB, `turn` is replaced by `"turn_omitted":"size"` and the hook still runs.
Child-agent turns have a non-null `session.parent_session_id`.

#### Provider call events

`before_provider_call` and `after_provider_call` run around each model request
of the agent loop: once per step of the tool loop, and again for the retry
that follows an automatic compaction after a context overflow. Compaction
summary requests and other single-request completions do not run them. They
accept no `matcher`.

`before_provider_call` data lists every request message in order with its
`role`, a `context_type` when the message has one, and one entry per block, so
`messages[i].blocks[j]` is block `j` of request message `i`. Text, tool call
and tool result blocks have the shape shown for `turn_end`; other blocks, such
as images and reasoning, appear as `{"type":"image"}` or
`{"type":"reasoning"}` without content. When the input would exceed 1 MiB,
`messages` is replaced by `"request_omitted":"size"`.

The response can change the request:

- `decision: deny` stops the turn with `reason`; no request is sent.
- `context` is appended to this request's system prompt, labeled untrusted.
- `system_prompt` replaces this request's system prompt.
- `edits` is an array of `{"message": i, "block": j, "text": "..."}` that
  replaces the text of a `text` block in a `user` message or of a
  `tool_result` block. An edit fails the hook, and with it the turn, when the
  indices are out of range, the block is in an assistant or context message
  (input origin labels are context messages and cannot be changed), the block
  is of another type, two edits name the same block, or `messages` was
  omitted. Edits are checked together before any is applied. Assistant
  messages are excluded because they are the model's own output and providers
  can reject changed assistant text next to reasoning blocks.

Message count, roles, block types, tool call IDs and `is_error` never change. The changes
apply to this request only and are not written to the session messages; the
next step builds its request from the session again and runs the hook again.
The changed request then passes the same secret check as every model request,
so text a hook adds cannot send a known secret. With automatic compaction and a
known local context window, Otto also re-estimates changed provider-visible
content without trusting an older usage anchor. If the hook expanded the
request beyond the hard input limit, the turn fails before the provider call;
the hook is not run a second time automatically because it may have external
effects. Opaque remote-compaction prefixes remain provider-sized. When anything
changed, Otto appends one `otto.hook.provider_request` record holding the
operation ID and only the changed values.

`after_provider_call` runs after the request settles, on success and on error.
`outcome` is `success` or `error`; `message` holds the response's text and tool
call blocks, with reasoning as a content-free placeholder. The response text has
already been streamed to the client, so this event cannot change it. A failing
`after_provider_call` hook shows a warning and the turn continues. Each
configured `before_provider_call` and `after_provider_call` hook runs
synchronously and adds its run time to every step.

Timeout is positive, at most 300 s, default 10 s; before hooks also consume the
operation budget. Input cap 1 MiB, stdout/stderr 64 KiB. Known secrets are
redacted both ways. Cancellation/timeout kills and reaps the process group.
Running package commands recheck authorization/resources every 500 ms. Hooked
calls and unknown effects are never automatically replayed after process loss.

### Lua handlers are not supported

Otto no longer includes a Lua engine. A `dev.otto` manifest whose hook or
custom tool sets `lua` fails to load with
`hook <event> declares the Lua handler <path>: Lua handlers are no longer supported; use a command handler`
(`tool <name> ...` for a custom tool). `otto plugin install` rejects the
package. An already installed package of this kind is skipped at load with
`plugin <name>: invalid snapshot manifest: <that error>`, and other packages
still load. Replace the `lua` field with a `command` argv. A standalone TOML hook
with `lua` fails the same way.

### Custom tools

The example registers `plugin__demo__inspect` (complete name ≤64 chars; package
dots become underscores). JSON Schema validates before launch; local references
work, external file/HTTP references do not. Authorization binds exact args,
command and package digest. Custom tools are never replayable.

Stdin is `{version: 1, event: "tool", workspace, tool, arguments, metadata}`;
metadata includes tool-call/operation IDs, attempt and authorized native scope.
Emit `{"content":"Inspection complete","is_error":false}`. `content` is
required, `is_error` defaults false. Nonzero exit, timeout, cancellation or
invalid output is an error; after possible dispatch, do not assume no effects.
