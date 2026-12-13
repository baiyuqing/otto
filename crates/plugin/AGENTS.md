# The otto-plugin crate

The [repository rules](../../AGENTS.md) apply. Plugin state files, the package
manifest and the trust digest are persistent formats. Keep them compatible.

- Scope: plugin install, trust and revocation, the package manifest, the guarded
  MCP server wrapper and the hooks runtime. Connecting plugin MCP servers to a
  session and building the per-session tool set stay in `otto-application`.
- Dependencies: `otto-skill`, `otto-mcp`, `otto-tool` and the lower crates.
  `otto-memory` only as a dev-dependency. Never depend on `otto-application` or a
  frontend crate. `otto-skill`, `otto-memory`, `otto-tool` and `otto-mcp` must not
  depend on this crate.
- Callers import `otto_plugin::<item>`. Neither this crate nor its callers
  re-export it.
- Package content is untrusted. Keep using the pinned filesystem operations for
  package paths, and keep revocation checks in `GuardedServer`.
- A test that needs the runtime composition belongs in `otto-application`, not
  here. A test-only item that a dependent crate needs is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-plugin`.
