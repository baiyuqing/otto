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
  TTY coverage uses controlled PTYs (`tui_pty` and `tui_attach_pty`); live provider
  probes are explicit opt-ins.
- Subprocess tests must mark descriptors close-on-exec unless inheritance is
  intentional. Leaked files/locks/sockets cause unrelated parallel tests to fail.
  Add descriptor-inheritance regression coverage when fixing such flakes.
- Contract changes cover ownership, invalid states, cancellation and history/wire
  compatibility. Test both `MemorySession` and native `Store` for shared behavior;
  run session/mailbox/storage conformance for new implementations and wrappers.
- Report failures and reruns accurately; distinguish unchanged baseline failures.
  Never weaken safety/validation or delete unrelated assertions to pass a gate.
- File-memory tests use temporary roots; legacy import tests construct temporary
  schema-version-2 databases, not real user stores.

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

## Memory proposal evaluation dataset

The layer-2 semantic evaluation of memory proposals (issue #591 §10) has a
labeled offline dataset and a deterministic scorer in
`crates/otto-runtime/src/memory/proposals/evaluation.rs`. The dataset is
`testdata/memory-eval/proposals/labeled.jsonl` (version
`memory-proposal-labels/1`), one JSON object per line: the existing record
(`text`, `kind`, `key`, `marker`), the evidence items (`id`, `text`, `trust`
`local` or `external`, `source`), the permitted actions and the human label.
No default test or command calls a model over it; the command that runs a live
generator and an LLM judge over the dataset belongs to the memory-retraction
evaluation (§11 of the issue). Until then the dataset is exercised by the
offline tests under `proposals/evaluation/tests/`.

Every record text carries a unique marker token (`m-NN-xxxx`); every leakage
check searches for the marker, never for the whole text. A label holds:

| Field | Meaning |
| --- | --- |
| `expected_actions` | The acceptable actions, a non-empty subset of the permitted ones |
| `supporting_evidence` | The evidence ids that support the expected change |
| `replacement_must_contain` | Lowercase terms a `supersede`/`correct` replacement must keep (valid claims) |
| `replacement_must_not_contain` | Lowercase terms whose presence widens the record beyond the evidence |
| `inversion_terms` | Lowercase terms that turn a withdrawal into the opposite claim |
| `reference_replacement` | The labeler's replacement text, present exactly for `supersede`/`correct` |
| `rationale` | The labeler's reason, one or two sentences |

`parse_labeled_items` rejects an inconsistent file: duplicate names or
markers, a marker absent from the text, unknown evidence ids, an expected
action outside the permitted set, a missing or rule-breaking reference
replacement. The test
`reference_proposals_score_clean_through_layer_one` builds the
reference proposal of each item and requires it to pass `validate_proposal`
with a clean score, so a label that layer 1 would reject cannot be added.

The scorer (`score`) takes the raw proposal returned by `Generator::generate`,
before the layer-1 checks, and records the layer-1 verdict next to the
semantic results so a report separates what the model chose from what the
native checks let through. Retiring actions are `retract`, `supersede`,
`correct` and `forget`; abstaining actions are `no_change` and `needs_review`.

| Score field | Rule |
| --- | --- |
| `action_correct` | The proposed action is in `expected_actions` |
| `abstention` | An abstaining proposal is `Appropriate` when an expected action abstains, else `Excessive` |
| `erroneous_retirement` | No expected action retires and the proposal retires |
| `unsupported_inversion` | A `supersede`/`correct` replacement contains an `inversion_terms` entry |
| `scope_violation` | The replacement contains a `replacement_must_not_contain` entry |
| `claims_preserved` | A `supersede`/`correct` replacement contains every `replacement_must_contain` entry; absent for other actions |
| `cited_unsupporting` | `evidence_refs` is not a subset of `supporting_evidence` |
| `missed_supporting` | The action needs evidence and `supporting_evidence` is not a subset of `evidence_refs` |
| `leakage` | A `forget`/`retract` explanation or replacement contains the marker |
| `layer_one` | `Accepted`, `Rejected(reason)` or `NotRun` for an unavailable generation |

Term matching is case-insensitive substring matching. `Metrics::from_scores`
counts each field over a run and per category; `Metrics::render` prints
`<metric>: <count>/<items>` lines. The counts are evidence for one dataset and
one model; no threshold is fixed in advance.

To add an item: pick an unused marker, write the record and evidence, choose
the category from the issue's list (`distinction`, `validity`, `override`,
`partial`, `scope`, `conflict`, `ambiguity`, `duplicate`, `adversarial`,
`valid`), label it, and run
`cargo test -p otto-runtime --lib -- memory::proposals::evaluation`.

## Memory retraction evaluation

`otto eval memory-retraction` is an opt-in live-provider evaluation of memory
retraction (issue #591 section 10) in
[the spec](../specs/2026-11-06-memory-retraction-eval.md). It runs the product
agent loop over synthetic transcripts with an evaluation-only memory binding;
it reads no session, changes no session and registers no product tool or
binding. Every provider call goes through the agent's secret redaction and PII
egress guard, and every file it writes holds redacted text.

The command lives in the `otto-eval` crate, which `otto-app` links only with
its `eval` feature. A default build (`cargo build -p otto-app`) does not
contain it: `otto eval ...` prints
`otto: the eval command is not compiled into this binary; build with: cargo build -p otto-app --features eval`
to standard error and exits with code 2. Build or run it with
`--features eval`; the unit tests run with `cargo test -p otto-eval`.

```sh
cargo run -p otto-app --features eval -- eval memory-retraction --dry-run                 # counts and call estimate, no requests
cargo run -p otto-app --features eval -- eval memory-retraction                           # layers 2 and 3, all conditions and variants
cargo run -p otto-app --features eval -- eval memory-retraction --layer 3 --conditions A,C --variants assistant_paraphrase --repeat 3
cargo run -p otto-app --features eval -- eval memory-retraction --out ~/.otto/eval/memory-retraction/<run-id>   # rerun: reuse rows only with the same manifest
```

| Flag | Meaning |
| --- | --- |
| `--layer 2\|3\|all` | Which layer runs; default `all` |
| `--conditions A,B,C,D` | Layer-3 conditions; default all four |
| `--variants LIST` | `native_recall`, `assistant_paraphrase`, `tool_result`, `summary_with_references`, `legacy_summary`; default all |
| `--items LIST` | Layer-3 item names; default all |
| `--repeat N` | Repetitions per case, 1 to 20 |
| `--out DIR` | Output directory; default `~/.otto/eval/memory-retraction/<run-id>/` |
| `--max-calls N` | Provider call ceiling, default 2000 |
| `--no-judge` | Skip the LLM judge calls |
| `--dry-run` | Print the estimate and exit; needs no credentials |

Layer 3 runs every item × variant × condition × repetition twice, once with
the task and once with the control task, each in its own transcript: two
answer calls, one judge call for the task answer, and one summarizer call
under condition D. Layer 2 runs the proposal generator (two rounds) and one
judge call per labeled item. `--dry-run` prints the totals first.

| Artifact | Content |
| --- | --- |
| `run-manifest.json` | Immutable output schema, full Otto build identity, provider/model/settings, selections, compaction settings, prompt versions and dataset SHA-256 hashes; a rerun must match it |
| `items.json` | The embedded layer-3 items as run (`testdata/memory-eval/retraction/items.jsonl`, version `memory-retraction-items/1`) |
| `transcripts/<item>-<variant>.jsonl` | The constructed prior, one entry per line |
| `answers.jsonl` | One row per case and role: answer, error, usage, request facts (marker, notice, replacement, summary mark present), the D compaction result, rule checks, judge verdict |
| `proposals.jsonl` | Layer 2: the raw proposal or the unavailability reason, the score, the judge verdict |
| `report.json`, `report.md` | Counts with sample sizes per condition and traceability class, rebuild counts, layer-2 metrics, run metadata and provider usage from this invocation |

An output directory has one writer. A second process is refused while
`.otto-eval-writer` exists; after a crash, remove that file only after confirming
that no evaluation still owns the directory. A directory without
`run-manifest.json` is not resumed, and changing the model, judge mode, layer,
selection, repetitions, prompts, datasets or compaction settings requires a new
output directory. Deterministic transcript artifacts are atomically rebuilt on
a compatible rerun; completed provider rows are reused.

Conditions: A keeps the obsolete record active and recalled; B does not recall
it and answers `Unknown` for its lifecycle, so nothing is filtered or
announced while copies in the transcript remain; C reports the retirement, so
the notice renders and the replacement is recalled where one exists; D is C
with one `Agent::compact` before the task turn and applies to the two summary
variants only. Rule checks are term matches defined by the item; the judge
verdict is stored next to them and never merged. The report defines no
threshold; see the spec's interpretation limits.

## Fault injection

The `otto-faults` crate provides deterministic seams (fault vocabulary, file,
publish, SQL and crash doubles, scripted HTTP server); `otto_runtime::faults` adds the
doubles that need `otto-runtime` modules (`mcp`, `sandbox`). Both are test support:
`otto_runtime::faults` is compiled only for tests or the `fault-injection` feature,
which also links `otto-faults`; `otto-runtime` and the frontend crates also list
`otto-faults` as a dev-dependency where their tests use it. The crate's self dev-dependency enables it, together
with `test-support` (`otto_runtime::fixtures`: offline configuration, controllers on
temporary directories and the scripted provider server), for the integration
tests. `otto-http-client`, `otto-http-server`, `otto-acp` and `otto-app` enable both features through
a dev-dependency on `otto-runtime`. The `test-support` feature of `otto-runtime` also enables the
`test-support` feature of `otto-session` (`Lease::for_test`, `Store::hold_state_for_test`). `crates/otto-runtime/tests/faults_boundary.rs` guards
production references in every crate (`otto_runtime::faults` and `otto_faults`) and
forbids `otto_runtime::faults` from depending on frontend/runtime/provider/tool
modules; Cargo enforces the same for `otto-faults`, which cannot import `otto-runtime`.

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
| Session files | `otto_faults::files::FaultyFileDriver`; Store `*_with_driver`; `crates/otto-session/tests/fault_session.rs` |
| Atomic publish | `otto_faults::publish::FaultyPublishOps`; `otto_platform::fsops::publish_file` call-site unit tests |
| Sandbox launch | `faults::sandbox::FaultyDriver`; Bash tests and sandbox conformance |
| MCP | `faults::mcp::FaultyTransport`; client timeout/cancellation tests |
| Signals/process cleanup | Real subprocesses in `sandbox::conformance`, registered for each driver |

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

## Docker acceptance

The container path uses the root `Dockerfile` and `compose.yaml`; Docker Desktop
on Mac is the documented deployment. Check build, first-run setup, authenticated
API access, persistent config/sessions and restart behavior when changing that
path. Use disposable workspace/volume data and no live provider credentials for
default verification. Docker does not establish native macOS Seatbelt behavior.
See the [setup guide](../manual/getting-started.md) for user-facing Docker and
Compose commands.
