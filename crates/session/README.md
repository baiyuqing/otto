# `otto-session`

`otto-session` owns session-file persistence for the native runtime. The workspace identity marker, its admission and the confined `Workspace` are in `otto-workspace`.

## Boundaries and layout

- [`src/lib.rs`](src/lib.rs) exposes the JSONL session store, repository abstractions, and event log.
- [`src/store.rs`](src/store.rs), [`src/prepared.rs`](src/prepared.rs), [`src/list.rs`](src/list.rs), [`src/fork.rs`](src/fork.rs), and [`src/permanent_delete.rs`](src/permanent_delete.rs) cover store operations and session lifecycle.
- [`src/repository.rs`](src/repository.rs) defines the repository contract; [`src/posix_repository.rs`](src/posix_repository.rs) provides its POSIX implementation.
- [`src/lease.rs`](src/lease.rs) and [`src/event_log.rs`](src/event_log.rs) implement writer leasing and per-turn event logging; supporting modules are in `src/lease/` and `src/event_log/`.
- [`src/failover.rs`](src/failover.rs) and `src/failover/` hold the commit guard (`CommitGuard`, an `otto_core::tool::CallGuard` that refuses a tool call once the lease is lost and syncs the workspace after a call with effects) and the process-wide writer registry (`failover::ownership`) that signal handling reads.
- [`src/encrypted.rs`](src/encrypted.rs) and `src/encrypted/` implement encrypted transcripts, compiled only with the `draft-encrypted-sessions` Cargo feature, which `otto-session` leaves off and `otto-cli` turns on in its default `env-encrypted-transcripts` feature. The codec is memory-only, and its nested `journal` adapter alone performs pinned-filesystem I/O. Only the local TUI, REPL and `--prompt` in `otto-cli` select this implementation, through `PassphraseSessionRepository`, when `OTTO_TRANSCRIPT_KEY` is set. The user-facing procedure is in the [interactive use manual](../../docs/manual/interactive-use.md#encrypt-a-local-transcript). No server, ACP or remote frontend uses it.

Dependencies are `otto-core`, `otto-transcript` (the `Session` port, the Pi v3 codec and the record types the store reads and writes), `otto-fs`, `otto-process`, `otto-random`, `otto-redact` (the record redactor; recall takes `otto_core::redaction::RecallRedaction`), `otto-events` (the turn event log reads `WireEvent`) and `otto-workspace` (the session directory key and session ownership of a workspace; `src/fsops.rs` converts its `Error` to `PiError`); `otto-assembly` imports this crate as `otto_session::...` without re-exporting it. Do not add provider, runtime, SQL, or `otto-assembly` dependencies here. Filesystem access uses `otto_fs`. Session history is append-only and compatible; the disk layout and lease files are shared across Otto processes. Read [`AGENTS.md`](AGENTS.md) before changing these contracts.

## Trace a change

For transcript persistence, start at `store.rs`, follow its repository and filesystem operations, then inspect the adjacent tests and the `Session` contract in `otto-transcript`. For concurrency or takeover behavior, trace `lease.rs` together with `event_log.rs` and `lease/event_segment.rs`. For the session directory of a workspace, trace `list.rs` into `otto_workspace::identity`. Update this guide in the same PR whenever a change alters the responsibilities, paths, or workflows documented here.

## Session family retention primitive

[`expire_session_families`](src/expiry.rs) checks active and archived session
families at a caller-provided time. The user-visible policy is in
[seven-day history retention](../../docs/manual/sessions.md#seven-day-history-retention).
It removes only a recognized family that has been idle for seven days, after
taking the parent and child journal writer locks without waiting. A family with
a lease is removed only when the lease is cleanly released (a release matches
the highest published epoch), and the clock never infers a release. It leaves
unreleased or ambiguous leases and orphaned, split, or unrecognized layouts
untouched. It uses file and family directory
modification times, not time spent reading a history. The pass requires a
trusted, locally controlled root: readers and writers that do not participate
in journal locking do not gain exclusion from this API. It is not a
transaction, and partial filesystem failures may need manual inspection.

## Encrypted transcripts (`draft-encrypted-sessions` feature)

The `draft-encrypted-sessions` Cargo feature exposes a hidden
(`#[doc(hidden)]`) API. The wire encoding is still marked draft (the markers
`OTTOENC-DRAFT` v1 to v3) and is not frozen. The local passphrase path is
reachable from `otto-cli` as described above. Encrypted transcripts through
`serve`, ACP or remote attach, and any Keychain integration, are not
implemented and need their own review ([repository rules](../../AGENTS.md)).
There is no automatic migration, plaintext compatibility cache or Keychain
use. The native `Store` can create and reopen Pi transcripts with an explicit passphrase using
`create_passphrase_transcript` and `open_passphrase_transcript`. Reopen validates
the encrypted journal before parsing Pi records in memory and never falls back
to plaintext. `create_passphrase_lazy` writes nothing until the first durable
write, as a plaintext lazy store does. `list_passphrase_transcripts` lists
`<id>.jsonl.ottoenc` files whose first bytes are the passphrase container
marker, without deriving a key.

[`src/passphrase_repository.rs`](src/passphrase_repository.rs) implements
`SessionRepository` over these transcripts for one workspace:
`PassphraseSessionRepository` creates, lists, opens, forks, archives, deletes and
reads custom data of `.jsonl.ottoenc` files. Resume listings enrich only the
returned rows with in-memory previews, keeping ID-only rows when the preview
cannot be read. Delete listings remain marker-only. The repository creates
sub-agent transcripts as `<id>/<task>-<child id>.jsonl.ottoenc` and refuses
plaintext paths. A fork is a
new session container with its own salt, written by `Journal::create_session`
with the copied records before it is published. `transcript_suffix`,
`transcript_jsonl` and `read_transcript` return the suffix and the decrypted Pi
JSONL, entries and messages of a transcript, so `otto-subagent`'s recovery,
task history and trace readers parse encrypted transcripts with the plaintext
parsers. Archive and delete share the plaintext implementation in
`prepared.rs` and `permanent_delete.rs`, which take the expected suffix and the
transcript identity from the caller; sidecars and the sub-agent directory use the
session stem from `transcript_stem_path` / `transcript_sidecar_path`, which is
`<id>` for both suffixes. Custom data is read without the journal lock, so a
transcript its writer holds open can be read. The local TUI, REPL and `--prompt`
in `otto-cli` select this repository when `OTTO_TRANSCRIPT_KEY` is set.
Activating a prepared transcript runs the plaintext open-time recovery
(`Store::recover`): dangling tool calls are repaired, or left for replay when
the caller's `with_replayable` function accepts all of them, and a `Recovery`
records them and an interrupted turn. `open_recovered_child` opens a
sub-agent transcript for `otto-subagent`'s recovery: under the journal lock it
first compares the file's device, inode and contents with the bytes recovery
read (`OpenCheck`), then repairs dangling tool calls without replay, as the
plaintext `Prepared::activate_checked` path does. It does not support session
failover; the journal's exclusive lock is the single-writer guarantee.

`SessionKey` imports exactly 32 bytes from a caller-owned authorized source (or
uses OS randomness); its owned bytes, RustCrypto cipher keys and owned decrypted
records are zeroized on drop. Debug representations redact keys, attribution
and bodies. This is best-effort memory hygiene, not protection from swap,
process inspection, caller copies or machine snapshots. No key serialization
or cloning API is provided.

`Journal::create_session`, `Journal::create_child` and `Journal::open_with_keys`
exclusively select `<stem>.jsonl.ottoenc` under the pinned root, where the stem
is `<id>` for a session and `<task>-<id>` for a sub-agent. They take a
`PassphraseKeys`, which holds caller-owned passphrase bytes (1–1024 bytes) in a
zeroized buffer and caches the Argon2id key of each salt it has seen, so one
process derives a salt's key once; past 256 keys the oldest is dropped and
derived again when needed. Derivation is synchronous, with
fixed RFC 9106 second-recommendation parameters (64 MiB, 3 iterations, 4 lanes,
32-byte output). Draft v2, the session container, stores a distinct marker and
a fresh 16-byte OS-random salt per file. Draft v3, the sub-agent container,
stores another marker and a copy of its parent session's salt; its key is
HKDF-SHA256-Expand of the parent's Argon2id key with the info
`otto-child-transcript-v1\0` followed by the child session ID, so a child opens
with the passphrase alone and costs no further Argon2id derivation. Marker and
salt are bound to every frame's authentication, a v2 file never opens as v3 or
the reverse, and a child copied under another ID fails to authenticate. The
file cannot choose its work factors. Wrong passphrases and salt tampering
release no records or append handle. Missing or invalid encrypted files never
select plaintext or raw-key storage. `Journal::create_with_passphrase` and
`open_with_passphrase` remain as wrappers for one passphrase. The raw-key
`Journal::create` / `open` still select the unchanged `<id>.ottoenc` draft v1.

`Context::new` validates an independently expected 32-lowercase-hex session ID,
workspace ID and stream purpose. `Writer::prepare_header` authenticates that
attribution; `prepare_record` uses RustCrypto `chacha20poly1305` 0.10.1
XChaCha20-Poly1305, with a new OS-generated 24-byte nonce on **every** preparation,
including abandoned-write retries. Associated data binds version, session,
workspace, purpose, canonical record length, contiguous sequence and previous
tag. A `PendingRecord` exposes ciphertext only and advances its uniquely
borrowed writer only on consuming `commit`, after the adapter confirms durable
I/O. Explicit writer phases distinguish the uncommitted header from the
appendable authenticated chain. Failed preparation does not mutate the chain;
pre-I/O limit rejection remains retryable. The pinned journal adapter revokes
append permission before attempting a write and permanently poisons that handle
on unknown I/O outcome (including disk-full, short write and sync error); it
never auto-replays an append. Reopening under the lifetime lock authenticates
the entire bounded container, then syncs both the file and pinned root before
returning history or an append handle; either sync failure returns
`CommitUnknown`, without repairing bytes. Invalid containers are never synced
or repaired. This can confirm a previously uncertain completed publication or
append, but it cannot detect rollback to a valid whole-frame prefix.
Create rejects an already-published ID before allocating a new temporary file.
Concurrent creators still rely on exclusive publication, not on that check.
A losing concurrent publication or an interrupted create can leave a ciphertext
temporary file behind. The current pinned root interface has no
inode-conditional unlink, so this draft does not attempt cleanup that could
remove a replacement or an ambiguously published file. Operators must not
blindly sweep temporary files while another writer may be creating sessions.

A successful full verification returns a `VerifiedContainer`; `into_parts`
moves verified history and append state without copying. An invalid header or
an available frame whose tag fails returns an error and no history.

`IncompleteTail` is **not** proof that the final write was torn. If the next
plausible frame extends past EOF, only the prefix before it is authenticated.
For example, in `A, B, C`, corruption of B's length can hide an intact C. The
reader does not scan for a new frame boundary. A `VerifiedPrefix` holds the
prefix's records and the writer that appends after its last frame; the codec
never changes the input bytes. The raw-key `Journal::open` refuses such a
container with `JournalError::Incomplete`. `Journal::open_with_keys` returns it
as `Opened::TornTail`, which writes nothing; `TornJournal::discard_tail` first
appends the unverified suffix, as ciphertext, to `<stem>.jsonl.ottoenc.torn`
and syncs it, then truncates the journal to the prefix and returns an append
handle. `Store::open_passphrase_with_keys` calls it only when the prefix
resolves to a valid session, as a plaintext open truncates an incomplete final
line, and returns a warning. In the example, B and C are both saved to the
`.torn` file. Archive moves that file with the transcript and permanent delete
removes it. Unlocked reads (`read_with_keys`, `decode_passphrase_bytes`) leave
the suffix out. Rollback to a valid whole-frame prefix cannot be detected by
this format.

Draft limits equal the plaintext transcript limits: 16 MiB per record
(`MAX_SESSION_ENTRY_BYTES`) and 256 MiB per container
(`MAX_SESSION_FILE_BYTES`). The record count is bounded only by the container
size. Workspace IDs are at most 256 ASCII bytes. Opening a container reads and
decrypts all of it into memory, as the plaintext store reads a whole session
file. No allocation is based on a larger untrusted length. Logical records must already be redacted;
the codec intentionally does not deserialize them or run tools. Wire bytes,
limits and fixture encodings require separate review before production freeze.

Exact dependency pins reuse locked `getrandom` 0.3.4 and `zeroize` 1.9.1; new
Argon2id and AEAD dependencies are optional and absent from the normal crate
dependency selection. This draft uses RustCrypto implementations, not custom
cryptography. Tests use only synthetic keys, passphrases and records; no real
credentials, provider or live Keychain is needed.

## Verification

Run `cargo test -p otto-session` for the default crate suite. From the repository
root, `make lint-encrypted-sessions test-encrypted-sessions` checks the draft
with its Cargo feature enabled, including integration and crash tests. To run
just the codec and journal unit tests, use the filtered command below.
Cargo uses the current checkout's ignored `target/` by default.

```sh
cargo test -p otto-session --features draft-encrypted-sessions --lib encrypted
```

The feature tests cover wrong key/attribution, header validation, tampering,
splice/reorder/duplicate/delete, abandoned-write fresh nonces, restore, tail
classification, bounded sizes, redacted Debug and a deterministic offline
scratch-file write/drop/reopen/no-plaintext/tamper check.

Run the default crate suite as well to check unchanged ordinary-session behavior.
For a focused iteration, use `cargo test -p otto-session <filter>`. The suite
includes fault-double coverage and storage-boundary checks; see
[`Cargo.toml`](Cargo.toml) for the `test-support` feature, which exposes test-only
accessors and is off in shipped builds. For full suite runs in a confined
workspace, keep the host `TMPDIR` outside every admitted checkout as described
in the [local verification guide](../../docs/development/workflow.md#local-verification).
