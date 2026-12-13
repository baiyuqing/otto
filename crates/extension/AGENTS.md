# The otto-extension crate

The [repository rules](../../AGENTS.md) apply. This crate holds plugins,
skills and the memory service client, and the tools that present skills and
memory to the model. Changes to those tools follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: plugin install, trust and revocation, the skill catalog and loader,
  the memory client and content guards, `SkillTool` and the memory tools.
  Connecting plugin MCP servers to a session and building the per-session tool
  set stay in `otto-application`.
- Dependencies: `otto-tool`, `otto-file-tools`, `otto-mcp`, `otto-config-store` and the lower
  crates. Never depend on `otto-application` or a frontend crate. `otto-tool` and
  `otto-mcp` must not depend on this crate.
- Callers import `otto_extension::<module>::<item>`. Neither this crate nor
  its callers re-export it.
- Package content, skill files and memory service output are untrusted. Keep
  using the pinned filesystem operations for package and skill paths, and keep
  revocation checks in `GuardedServer`.
- A test that needs the runtime composition belongs in `otto-application`, not
  here. A test-only item that a dependent crate needs is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-extension`.
