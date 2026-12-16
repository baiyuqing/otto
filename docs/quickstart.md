# Your first conversation with Otto

Otto runs in your terminal and can explain code, draft text or make changes
in a project. Your model provider receives the conversation. Start with a
non-sensitive example. **You don't need to edit a configuration file.**

## 1. Connect one model

Follow [Install from source](../README.md#install-from-source) through
`otto setup`. If Otto is already installed but has no model, run `otto setup`
in your terminal. Choose a model your account can use.

| Your access | Next step in the terminal |
| --- | --- |
| ChatGPT | Run `otto login` and follow the sign-in instructions. |
| Claude API | Set the API key privately in the environment variable selected during setup. |
| OpenAI-compatible API | Use your provider's endpoint during setup and set the chosen key variable privately. |

Don't paste a key into chat or TOML. [First use](../README.md#first-use)
has more detail. If you've already configured Otto, skip to step 2.

## 2. Try a small task

In your terminal, change to the folder where you want to work and run `otto`.
At the **Otto prompt**, try:

> Draft a three-item checklist for reviewing a README. Don't use tools.

If you get a checklist, your model connection works. For a first project task,
try “Summarize the README in this folder without changing any files.”
Memory, MCP, Telegram and custom agents are all optional.

## 3. Pick up where you left off

Start `otto` in the same folder and type `/resume` to choose a saved session.
Use `/new` for a fresh conversation or `/help` for commands.

Stuck before your first reply? See [troubleshooting](manual/troubleshooting.md).
Once chat works, ask “How do I change models just for this conversation?”
or browse the [cookbook](cookbook.md).
