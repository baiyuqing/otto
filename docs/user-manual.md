# Otto user manual

Choose a topic below. Each page owns its current behavior and setup; use
[`otto --help`](manual/getting-started.md#command-line-reference) and `/help`
for commands available in your installed version.

| Topic | Covers |
| --- | --- |
| [Getting started](manual/getting-started.md) | Installation, sign-in, CLI and configuration |
| [Interactive use](manual/interactive-use.md) | TUI/REPL, sessions, context strategies and headless mode |
| [Slash command reference](manual/slash-commands.md) | Interactive command lookup |
| [Sessions and context](manual/sessions.md) | Session history, JSONL and compaction |
| [Session JSONL reference](manual/sessions.md#session-jsonl-reference) | Record types, message roles, custom records and model-context visibility |
| [Safety and tools](manual/safety-and-tools.md) | Approvals, sandbox, tools and sub-agents |
| [Shell sandbox and endpoint trust](manual/shell-sandbox.md) | Shell access, approvals and provider endpoints |
| [Limits and deadlines](manual/limits.md) | Timeouts, output and progress limits, parallelism, removed keys |
| [Servers and connectors](manual/servers-and-connectors.md) | HTTP API, ACP, chat clients and diagnostics |
| [HTTP API reference](manual/http-api.md) | Routes, events, errors and [input identity](manual/http-api.md#input-identity-and-control-dialogue-receipts) |
| [ACP](manual/acp.md) | Stdio and Unix socket attach |
| [Chat connector guide](manual/chat-connector.md) | Telegram setup and operation |
| [Logs and diagnostics](manual/observability.md) | Logs and metrics |
| [Automation](manual/automation.md) | Agent definitions, write policies and workspace identity |
| [Memory](manual/memory-and-extensions.md) | Plugin memory source, memory commands, recall and local command history |
| [Skills and extensions](manual/extensions.md) | Skills, MCP, plugins and hooks |
| [Troubleshooting](manual/troubleshooting.md) | Common failures and recovery |

For internals and contribution rules, see the [development guide](development.md).
