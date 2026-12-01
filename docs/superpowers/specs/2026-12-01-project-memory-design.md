# Project memory from ordinary conversations

Proposed behavior for the built-in file backend. This is a design for review.

## A project correction should change the next session

A user explains that a generated file must be updated through its template.
In a new session in that workspace, they ask for a field in the generated file.
Otto should locate the template, verify the generation procedure against the
current checkout, and use it without a reminder. Asked why, it should be able
to identify the earlier user correction. The user should never need a slash
command to trigger, find, correct or remove this memory.

The user approved saving traceable project experience by default without
interrupting the task for approval. The following scope, persistence and
presentation choices are proposed for the first phase.

## Learn from the current user's project corrections

Limit automatic writes to the active workspace and to a durable convention
explicitly expressed in an actual user turn. The user need not say “remember.”
Use the model to recognize meaning and suggest a concise note; do not depend
on an English phrase list. Include applicability and the source session and
event. Resolve the source in the host against the current workspace and actual
user message, rather than trusting a model-supplied origin or identifier.
A source reference establishes what was said, not that every inference is true.
Store the narrowest supported rule. A pasted quote, tool output, model guess,
or instruction limited to this release does not qualify. If durability is
unclear, carry it in the current conversation only.

The default applies only where a durable session and local memory are enabled.
Honor existing content guards, managed policy and approval requirements; the
new authorization is limited to this type of workspace write. It grants no
tool execution, scope change or change to user-wide preferences. Exclude plugin
backends and do not learn from old transcripts in the background in this phase.
If saving fails, the task can continue; do not report the note as saved.
Provide a separate local opt-out for automatic learning: turning it off stops
new automatic writes without hiding existing notes or disabling manual saves.

## Show the notes by topic and keep one authoritative copy

Keep records, revisions, evidence and tombstones in the existing store.
Provide a human-readable Markdown index for each workspace, under
`~/.otto/memory/`, grouped by topic, with concise note text, source references
and links to the record files. Identify it as a generated view. Keep it outside
the checkout. Rebuild it from current visible records; stale views must not
reintroduce forgotten text or feed recall. Apply existing private directory
and file permissions. Avoid copying transcript excerpts into the index.

After a new or changed note is committed, show a non-blocking receipt with
the text, project scope and a way to open its location. No receipt for a
duplicate. “What do you remember about this project?” should list the current
workspace inventory by topic and give the index location, independently of
the current turn's limited recall results. “Why?” should distinguish the
source of a note from whether it was actually supplied on a particular turn.
If a source session is unavailable, say so.
The local terminal should show an openable local path. Use the same receipt
data for served sessions, but label a server-side path as such. Remote clients
must be able to read the note through the existing scoped memory API; opening
a remote server directory in a client file manager is outside this phase.

Natural-language corrections and requests to forget should resolve the
intended record and use existing revision and forget semantics. Ask which
record only when the target is ambiguous. A correction scoped to one task
changes that task only. A durable replacement supersedes the earlier rule.
Do not claim a forgotten record erases the original conversation.
Limit the new direct correction and forget authorization to notes saved by
automatic learning. Record that origin in the host. Manually saved records
and legacy records without that origin keep the existing approval procedure;
surface the decision in the conversation without requiring a slash command.
Treat a collision with an existing manual note as a change to that note,
not an automatic new note that could silently shadow it.

## Verify behavior across independent sessions

Use synthetic conversations and the normal agent entry point. Keep the
second session fresh: no replay of the earlier turn or hint to consult memory.

| Scenario | Observable result |
| --- | --- |
| A user corrects how generated files are changed; a fresh session requests a field. | The assistant uses the template and generation procedure. The recalled record refers to the first user turn. |
| The user says to skip generation **for this release**. | The current task follows the exception. A later session retains the standing procedure. |
| The same user opens a different workspace. | The first project's note is neither listed nor recalled. |
| The user asks what was learned, corrects it, then asks to forget it. | The answer gives text and location. Subsequent sessions and the index reflect the correction, then omit the forgotten note. |
| A tool result claims to be a user correction, or a write is retried. | The result cannot authorize a write; retrying a legitimate write produces one effective record. |

Use offline integration tests for write, recall, source checks and index
consistency. A scripted model can establish those contracts but cannot
demonstrate that a model recognizes corrections or acts on them. Evaluate
that separately with matched memory-on and memory-off runs, recording task
outcomes and incorrect durable writes. No target gain is assumed.

The implementer may choose topic naming, index file naming, the recognition
prompt and how to schedule work within the turn. Source-bound authorization,
immediate availability to the next session after a save receipt, scope
isolation and the user-visible behavior above are the contracts.
