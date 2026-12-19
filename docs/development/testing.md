# Testing

[Development guide](../development.md) · [Verification commands](workflow.md#local-verification)

## Tests

Feature/fix tests must exercise observable inputs, states and failure paths, not
implementation structure. They must fail when the behavior breaks. If this is
not evident, name the failing assertion in the PR; do not revert the change
locally to prove it. Run focused tests before opening the PR; documentation-only
changes need no new tests.

- Keep unit tests adjacent to their modules and integration tests in crate
  `tests/` directories. Prefer `#[test]`, `#[tokio::test]` and temporary roots.
- Default tests are offline: no real providers, credentials or external services.
  TTY coverage uses controlled PTYs (`tui_pty` and `tui_attach_pty` in `otto-cli`, which drive the `otto` binary; the TUI unit and rendering tests are in `otto-tui`); live provider
  probes are explicit opt-ins.
- Subprocess tests must mark descriptors close-on-exec unless inheritance is
  intentional. Leaked files/locks/sockets cause unrelated parallel tests to fail.
  Add descriptor-inheritance regression coverage when fixing such flakes.
- Close-on-exec does not release a `flock` at `close` while another test in the
  same process is spawning a child: `fork` and `posix_spawn` copy every
  descriptor, and the copies stay open until `exec`. A test that closes a
  locked journal and then relocks it, or expects a single non-blocking lock
  such as expiry's to succeed, retries for `SESSION_LOCK_SPAWN_GRACE`
  (`fsops::lock_exclusive`, `expire_until` in `otto-session` expiry tests);
  this also covers a directory lock expiry takes, whose failure is counted as
  a skipped family. A test that widens that window on purpose, such as a `pre_exec`
  sleep, re-executes the test binary and runs its scenario there
  (`reopening_a_session_during_spawn_does_not_look_like_another_process`).
- Timing tests leave margin for a loaded machine. The lease stall tests use
  100 ms keeper ticks: with 50 ms ticks the 150 ms grace period was shorter than
  one heartbeat write and sync under `cargo mutants -j 4`.
- Mutation testing (`cargo mutants`) counts a test that prints `SKIP` and
  returns as passing for every mutant. Run it outside any sandbox with
  `OTTO_REQUIRE_SEATBELT=1`, as `make sandbox-acceptance` does, so that a
  Seatbelt test that cannot run fails the unmutated baseline instead.
- Contract changes cover ownership, invalid states, cancellation and history/wire
  compatibility. Test both `MemorySession` and native `Store` for shared behavior;
  run session (`otto_transcript::conformance`), mailbox (`otto_core::conformance`)
  and storage conformance for new implementations and wrappers.
- Report failures and reruns accurately; distinguish unchanged baseline failures.
  Never weaken safety/validation or delete unrelated assertions to pass a gate.

## Encrypted journal process-exit coverage

`cargo test -p otto-session --features draft-encrypted-sessions --test encrypted_crash` starts a separate process and terminates it at four boundaries. After a death before publication, opening by ID must not adopt the orphan. After publication but before directory sync, reopening a still-visible file must authenticate its header. After a torn append, opening must preserve the bytes and refuse a writer. After the last sync but before acknowledgment, the recorded message must appear exactly once without replay. Each test requires the expected child exit status; a failed setup is not a simulated crash. These checks retain kernel writes: they do **not** prove behavior across physical power loss or device failure.

## macOS keychain acceptance

The [foreground keychain procedure](macos-keychain-acceptance.md) checks device-local storage and fresh user authorization with a synthetic item. It is not evidence that session journals are encrypted.

## Provider fault transports

Offline provider fixtures must explicitly authorize their own endpoint origins
with `TrustedEndpoint` and use `new_trusted`. Do not inject a `reqwest::Client`:
providers own their no-redirect transport. ChatGPT and OpenAI-compatible fault
tests can shorten socket reads with `with_test_read_timeout`, available only
under `test` or `test-support`; it preserves existing authorization failures and
the provider's redirect policy. Use `with_model_idle_timeout` for model-output
idle bounds instead of socket-read behavior.

## Fault injection

The `otto-faults` crate provides deterministic seams (fault vocabulary, file,
publish, SQL and crash doubles, scripted HTTP server); `otto_assembly::faults` adds the
doubles that need `otto-assembly` modules (`mcp`, `sandbox`: the decorators over `otto_mcp::Transport` and the sandbox driver). Both are test support:
`otto_assembly::faults` is compiled only for tests or the `fault-injection` feature,
which also links `otto-faults`; `otto-assembly`, `otto-controller` and the crates whose tests use it (for example
`otto-session`, `otto-provider`, `otto-mcp` and `otto-subagent`) also list
`otto-faults` as a dev-dependency. The crate's self dev-dependency enables it, together
with `test-support` (`otto_assembly::fixtures`: offline configuration, `Builder` and `Shared` on
temporary directories and the scripted provider server, and `otto_controller::fixtures`: controllers on
temporary directories and `runtime_session`), for the integration
tests. `otto-controller` enables both features through its self dev-dependency and a dev-dependency on `otto-assembly`.
`otto-http-server`, `otto-acp` and `otto-tui` enable them through dev-dependencies on `otto-assembly` and `otto-controller`, and `otto-cli` through a dev-dependency on `otto-assembly`.
`otto-http-client` has no such dev-dependency. The `test-support` feature of `otto-assembly` also enables the
`test-support` feature of `otto-session` (`Lease::for_test`, `Store::hold_state_for_test`), of `otto-sandbox` (`skip_seatbelt_test`) and of `otto-provider` (`with_model_idle_timeout`, `with_test_read_timeout`). `crates/controller/tests/faults_boundary.rs` guards
production references in every crate (`otto_assembly::faults` and `otto_faults`) and
forbids `otto_assembly::faults` from depending on frontend/runtime/provider/tool
modules; Cargo enforces the same for `otto-faults`, which cannot import `otto-assembly`.

A `FaultPlan<Op>` holds rules with operation, subject filter (`Any`, `NameSuffix`,
`NameContains`, `SqlPrefix`), trigger (`Always`, `Nth`, `FromNth`, counted from 1)
and effect:

| Effect | Meaning |
| --- | --- |
| `Before(error)` | No operation/effect happened |
| `After(error)` | Operation happened; acknowledgement was lost |
| `Short { keep, error }` | Partial write then failure |
| `Exit`, `ExitAfter`, `ShortExit` | Process exits with 86; no destructors |
| `Hang` | Async blocking until exercised recovery; synchronous decorators reject it |

Always call `plan.assert_all_fired()` after the code under test. Unchecked plans
with rules panic on drop in debug builds. Verify state/effect certainty after the
fault, not merely the returned error. Before/after faults are not interchangeable.

### Seams and entry points

| Seam | Implementation / focused coverage |
| --- | --- |
| HTTP/SSE | `otto_faults::http`: raw TCP loopback server with controlled chunks, barriers and disconnects |
| SQL | `otto_faults::sql::FaultySqlDriver` (implements `otto_storage::SqlDriver`); repository `open_with_driver`; `tests/fault_storage.rs`; SQL layer and SQLite driver unit tests: `cargo test -p otto-storage` |
| Session files | `otto_faults::files::FaultyFileDriver`; Store `*_with_driver`; `crates/session/tests/fault_session.rs` |
| Atomic publish | `otto_faults::publish::FaultyPublishOps`; `otto_fs::publish_file` call-site unit tests |
| Sandbox launch | `faults::sandbox::FaultyDriver`; Bash tests and sandbox conformance |
| MCP | `faults::mcp::FaultyTransport`; client timeout/cancellation tests |
| Signals/process cleanup | Real subprocesses in `otto-sandbox` `conformance_tests`, registered for each driver |

SQL subjects are database paths for connection/transaction operations and SQL
text for statements. Select statements with `SqlPrefix`. A commit failure other
than busy/constraint is `CommitUnknown`; uncertain commits or failed rollbacks
poison the connection so later operations return `Closed`. Never infer rollback
from a lost acknowledgement. `tests/storage_boundary.rs` prevents repositories
from bypassing injected drivers with direct connection opens.

File subjects are root/journal names as defined by the operation enum. Journal
publication uses the final `.jsonl` name, while partial writes count actual
`Write::write` calls. Wrap the entire driver so nested roots/journals are covered.

Atomic publishing creates an exclusive, no-follow temporary file in the target
directory, writes/syncs it, renames and syncs the directory. `PublishMode::Exclusive`
leaves an existing destination untouched. Faults cover `CreateTemp`, `Write`,
`FileSync`, `Rename`, `DirSync`; only a failed directory sync after successful
rename reports `committed = true` (unknown durability). Earlier failures clean
the temporary file, except an existing entry rejected at `CreateTemp`. Tools
must preserve this effect certainty instead of suggesting safe replay.

MCP `Hang` deliberately ignores cancellation to test the client's timeout/grace
boundary. Process cases cover ignored TERM, escalation to KILL, surviving
background descendants, deadlines and cleanup after leader exit. Run driver
conformance on the actual supported host: Linux cannot validate Seatbelt.
Seatbelt tests call `skip_seatbelt_test`, which prints `SKIP` and returns, or
panics when `OTTO_REQUIRE_SEATBELT=1` (set by `make sandbox-acceptance`).

## Docker acceptance

The container path uses the root `Dockerfile` and `compose.yaml`; Docker Desktop
on Mac is the documented deployment. Check build, first-run setup, authenticated
API access, persistent config/sessions and restart behavior when changing that
path. Use disposable workspace/volume data and no live provider credentials for
default verification. Docker does not establish native macOS Seatbelt behavior.
See the [setup guide](../manual/getting-started.md) for user-facing Docker and
Compose commands.
