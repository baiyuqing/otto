# The otto-skill crate

The [repository rules](../../AGENTS.md) apply. Changes to the `skill` tool's
name, schema or description follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: the skill catalog, loader, frontmatter parser, prompt section and
  `SkillTool`. Installing plugins and connecting their MCP servers are in
  `otto-plugin` and `otto-application`.
- Dependencies: `otto-tool`, `otto-file-tools` and the lower crates. Never depend
  on `otto-plugin`, `otto-memory`, `otto-mcp`, `otto-application` or a frontend
  crate. When another crate needs something from here, expose it here instead of
  copying it.
- Callers import `otto_skill::<item>` and `otto_skill::tool::<item>`. Neither this
  crate nor its callers re-export it.
- Skill content is untrusted. Keep reading skill paths through the pinned
  filesystem operations of `otto-fs` and `otto_workspace::confined`.
- `SkillTool` declares `retry_safety` explicitly. The scan in
  `otto-application/src/runtime/retry_safety.rs` checks this.
- Unit tests sit next to the code. Run them with `cargo test -p otto-skill`.
