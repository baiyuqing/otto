# Changelog

Weekly notes for changes on `main` and links to published release notes.
See the [user manual](docs/user-manual.md) for current behavior and the
[changelog rules](docs/development/workflow.md#changelog) for maintenance.

## Unreleased

- Source and Docker builds now use Rust 1.101.0.

- ChatGPT and Claude HTTP failures now show recognized backend error fields or explain
  why the response yielded no details. Local diagnostics link those safe
  fields to the request attempt without recording the raw response.

- In the TUI, dragging the mouse over popup text, such as the `/session`
  details, now selects and copies it, as a transcript drag already did. See
  [interactive use](docs/manual/interactive-use.md#copy-session-details).

- The TUI `/model` picker filters as you type: every space-separated word must
  occur in `provider/model_id`, so `opus 5.6` finds `claude/claude-opus-5-6`.

- `--thinking`, `/thinking` and the `thinking` model setting now apply to Claude
  models; they were ignored before. A `thinking` value already in your
  configuration or a resumed session now takes effect, which can change token
  use, and a level the model does not support fails with HTTP 400 (for example
  any level on Claude Haiku 4.5, or `xhigh` on Claude Sonnet 4.6). See
  [getting started](docs/manual/getting-started.md) for the levels per model.
  Claude responses that think for more than 5 minutes no longer hit the
  model-output idle timeout.

- Otto now knows the limits of `claude-opus-5-6` and `claude-sonnet-5-6`
  (1M-token context window, 128K output tokens). Select them with
  `--model claude/<model ID>` or add them to `[providers.claude]`. They are not
  presets, because Otto does not yet replay signed thinking during tool use. See
  [getting started](docs/manual/getting-started.md).

- Exiting the TUI or REPL no longer hangs after a sandboxed command's run was
  dropped before it finished (for example when its turn was cancelled). The
  sandbox close waited for that command's entry, which nothing removed, so the
  process kept running after the terminal was restored and ignored Ctrl-C.
  A dropped run now leaves the sandbox's set of running commands at once and
  its process group is killed with `SIGKILL`.

- Left-click a visible HTTP or HTTPS URL in TUI chat to open the local default
  browser. Dragging still selects and copies text. Automatic approval reviews
  now show only a status line until a human decision is needed.

- A sandboxed command now returns soon after its main process exits and its
  process group is gone. It could return up to the cancellation grace
  (`[agent].cancellation_grace`, 5 s by default) later when the group was not
  observed gone at the exit: on macOS the process-group check briefly answers
  `EPERM` after the exit, and a background process with redirected output
  (for example `cmd >/dev/null 2>&1 &`) exits on the `SIGTERM` sent at the
  exit only after that check. On macOS the delay could make the Seatbelt
  startup self-test exceed its 5 s budget, which left the `bash` tool
  unavailable (`unknown tool: bash`) until otto restarted. After the exit,
  otto now checks the group again at intervals that grow from 1 ms to 50 ms.

## Weekly archive

- [2026-12-14](docs/changelog/2026-12-14.md)
- [2026-12-07](docs/changelog/2026-12-07.md)
- [2026-11-30](docs/changelog/2026-11-30.md)
- [2026-11-23](docs/changelog/2026-11-23.md)
- [2026-11-16](docs/changelog/2026-11-16.md)
- [2026-11-09](docs/changelog/2026-11-09.md)
- [2026-11-02](docs/changelog/2026-11-02.md)

## 0.5.0 - 2026-11-07

[Release notes](docs/changelog/releases.md#050---2026-11-07)

## 0.4.8 - 2026-10-08

[Release notes](docs/changelog/releases.md#048---2026-10-08)

## 0.4.5 - 2026-10-07

[Release notes](docs/changelog/releases.md#045---2026-10-07)

## 0.4.4 - 2026-10-07

[Release notes](docs/changelog/releases.md#044---2026-10-07)

## Earlier compatibility

[Release notes](docs/changelog/releases.md#earlier-compatibility)
