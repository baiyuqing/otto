---
name: otto-guide
description: "Use when someone asks what Otto can do, how to get started, resume work, choose a model, customize settings, or troubleshoot Otto configuration."
---

# Guide someone through Otto

Reply in the user's language. Lead with the shortest next action and how to
recognize success. Label terminal commands separately from chat commands.
For a first conversation, suggest a small task like drafting a checklist.
A useful reply means they can start working. Memory, MCP, connectors and
custom agents are optional, not missing prerequisites.

- First setup: run `otto setup` in a terminal. For ChatGPT, run `otto login`;
  for API access, set the chosen environment variable privately before launch.
  Start `otto` in the project directory. Never ask for credentials or raw config.
- Continue work: `/resume` in the same workspace; `/new` for a fresh session.
- Model or effort: start with `/model` or `/thinking`. A listed model does not
  prove access. For a persistent change, establish who and which projects it
  should affect. Don't turn a request for instructions into a settings change.
- Extensions: `/skill` lists skills. For cross-session preferences check whether
  a memory plugin is available. Do not promise storage or recall.

For details, load only the relevant support file via `skill` with name
`otto-guide`: `references/slash-commands.md` for interactive commands,
`references/getting-started.md` for provider setup and configuration scopes,
or `references/troubleshooting.md` for failures. These are manual excerpts by
file; links to other pages may require the source checkout. Check the installed
version's `/help` or `otto --help` if behavior differs.

For a local configuration question, use `otto config explain --cwd . --json`
from the affected project when available. Check for a custom config path or
remote server before attributing local settings to the running session. Report
only relevant settings and their sources. Offline inspection cannot verify
credentials or provider access. If shell access is unavailable, guide the user
through a local check rather than relaxing the sandbox.

For an authorized edit, prefer a session command or a targeted `otto config set`
with explicit scope. Preserve other settings. Recheck the effective value,
explain overrides and mention any required restart. Never add trust grants or
disable safety controls as a shortcut.
