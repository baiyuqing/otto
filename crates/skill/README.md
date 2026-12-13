# `otto-skill`

`otto-skill` holds the skill catalog and loader and the `skill` model tool that returns a skill's content.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the skill `Catalog` (discovery under `~/.otto/skills` and `<workspace>/.otto/skills`, plus package skills added by `extend_plugin`), `Skill`, `Contract`, `load` and `list_files`. Every read goes through the pinned filesystem operations of `otto-fs`.
- [`src/frontmatter.rs`](src/frontmatter.rs): YAML frontmatter parsing (`Fields`, `parse`).
- [`src/prompt.rs`](src/prompt.rs): the prompt section that lists skills, and the text helpers `collapse_whitespace`, `escape_html` and `truncate_chars`.
- [`src/tool.rs`](src/tool.rs): `SkillTool`, `skill_definition` and `SKILL_RETRY`. The tool answers with a skill's Markdown body or with one file inside the same skill directory.

## Boundaries

- Dependencies: `otto-tool` (the `Tool` trait and `result` helpers), `otto-file-tools` (`MAX_READ_FILE_BYTES`), `otto-core`, `otto-fs`, `otto-workspace` and external crates (`nix`, `serde`, `serde_json`, `tokio-util`, `async-trait`). It never imports `otto-plugin`, `otto-mcp` or `otto-assembly`.
- Dependents: `otto-plugin` (adds package skills to a `Catalog`), `otto-subagent` (skill-defined subagents and prompt helpers), `otto-assembly`, `otto-controller` (builds the catalog and the tool), `otto-cli` and `otto-http-server` (list skills).
- Skill files are untrusted text. `allowed-tools` is parsed but never turned into an enforcement decision.
- The tool name, input schema and description are the contract with the model, pinned by `otto-controller/tests/definition_parity.rs` against `testdata/tool_definitions.jsonl`.

## Trace a change

For how a skill is found and read, start at `Catalog::discover` and `load` in `src/lib.rs`. For what the model sees, start at `skill_definition` in `src/tool.rs` and `prompt_section` in `src/prompt.rs`.

## Verification

Run `cargo test -p otto-skill`, then `cargo test -p otto-controller --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
