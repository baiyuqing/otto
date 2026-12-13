# otto-config

`otto-config` holds Otto's configuration schema, TOML parsing, layered merge and resolution. It uses no filesystem or environment access: the caller supplies file text, the home directory, environment values and source trust. The crate `otto-config-store` reads and writes the files, reads the environment and calls this crate for the schema and the resolution logic. It depends on `otto-core` (approval settings), `otto-turn-limits` (budget and progress policy), `otto-model-catalog` (model limits), `serde`, `serde_json`, `regex`, `thiserror`, `toml` and `url`.

## Modules

| Module | Contents |
| --- | --- |
| `lib.rs` | `File`, `parse`, `ConfigError`, provider identifiers and the re-exports of each domain's types and `resolve_*` functions |
| `layered` | Presence-preserving merge, source authority, provenance and managed constraints (`layered/provider_merge.rs` merges provider tables) |
| `edit` | In-place edit of one key or table of already-read text, preserving supported comments and layout |
| `resolve` | `resolve`, `Runtime` and the resolution of budget, compaction, deadlines, model selection and server bootstrap (`resolve/`) |
| `agents`, `approval`, `failover`, `mcp`, `memory`, `plugins`, `projects`, `providers`, `sandbox`, `sandbox_setup`, `server`, `skills`, `ui` | One configuration table each: schema, defaults and its `resolve_*` function |
| `endpoint` | Provider endpoint parsing and validation |
| `model_selector`, `model_presets` | The `provider/model` selector and the built-in model catalog |
| `duration` | Go-style duration parsing |

The context-window catalog (`ModelLimits`) is in `otto_model_catalog` because the Claude request codec in `otto-core` reads it.

## Boundaries

- Never serialize merged or defaulted configuration back over an owning source. Writers use `edit` and must reject changes beyond the intended key or table.
- `layered` owns source authority and provenance. Native callers supply I/O and trust.
- Callers import `otto_config::<item>`. Neither this crate nor its callers re-export it.

## Verification

Run `cargo test -p otto-config`. `tests/io_boundary.rs` fails on filesystem, process, network, environment, stdio and clock access outside `#[cfg(test)]`. `src/sample_config_tests.rs` parses `examples/config.example.toml`. A change to a table also needs the native loader tests: `cargo test -p otto-config-store`.
