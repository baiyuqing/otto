# Otto cookbook

[First conversation](quickstart.md) · [Full manual](user-manual.md)

Use commands starting with `/` inside Otto. Run commands starting with `otto`
in your terminal. You can also ask in plain language: “How can I do this
without changing my defaults?” The bundled `otto-guide` helps with these
questions. Check `/skill otto-guide` for its details.

## Work on a project

- **Start elsewhere:** run `otto --cwd ./project` from the parent directory.
- **Continue yesterday's work:** open the same workspace and type `/resume`.
  Use `/new` to keep an unrelated task separate.
- **Understand a codebase:** ask “Read the README and point me to the entry
  point. Don't edit anything.” Review any tool requests before approving.

## Change a preference

- **Try another model:** use `/model` to see your choices. Account access is
  separate from the list. Use `/thinking` to check reasoning effort. See the
  [command reference](manual/slash-commands.md) for saving changes.
- **Understand the setup file:** compare the [minimal ChatGPT example](../examples/config/minimal.toml)
  with your user settings. Don't replace an existing file with the example.
- **Find out why a value didn't stick:** run `otto config explain --cwd . --json`
  in the affected project. Look for the source of the setting and any ignored
  or overridden values. This [offline check](manual/getting-started.md#inspecting-and-editing-scopes)
  doesn't validate a login. If you launch with `--config`, use the same path here.

## Add only what you need

| I want to… | Start here |
| --- | --- |
| Browse instructions Otto can reuse | Type `/skill` or [install a skill](manual/extensions.md). |
| Connect a tool server | Follow the [MCP setup](manual/extensions.md). |
| Remember preferences across conversations | Check the [optional memory plugin](manual/memory-and-extensions.md). |
| Delegate a recurring task | Read about [agent definitions](manual/automation.md). |
| Chat from Telegram | Set up [otto-connect](manual/servers-and-connectors.md). |
| Understand a blocked command | Check [sandbox support](manual/shell-sandbox.md) before changing permissions. |
