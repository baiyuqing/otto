// The six protocol operations.
import * as crypto from "node:crypto";
import {
  MemoryError,
  SERVICE,
  asNamespace,
  parseForget,
  parseInspect,
  parseLifecycle,
  parseRecall,
  parseRemember,
  type MemoryRef,
  type Namespace,
  type RecallItem,
  type Scope,
} from "./protocol";
import { firstLine, isType, normalizeDescription, parseMemory, type MemoryType } from "./frontmatter";
import {
  NAME_RE,
  deleteMemory,
  filePath,
  listEntries,
  mapFsError,
  readFileSafe,
  regenerateIndex,
  resolveDir,
  revisionOf,
  withLock,
  writeMemory,
  type Entry,
} from "./storage";

const MAX_ITEM_CONTENT_BYTES = 8 * 1024; // Otto rejects longer item content.
const READ_LIMIT_BYTES = 64 * 1024;

type Json = Record<string, unknown>;

export function describe(): Json {
  const cap = (operation: string, extra: Json = {}) => ({
    operation,
    effects: [],
    supports_delegated_learning: false,
    idempotent: false,
    conditional_updates: false,
    forget_targets: [],
    forget_levels: [],
    ...extra,
  });
  return {
    identity: SERVICE,
    version: 1,
    capabilities: [
      cap("recall", { idempotent: true }),
      cap("inspect", { idempotent: true }),
      cap("remember", { effects: ["change_memory"], supports_delegated_learning: true }),
      cap("forget", {
        effects: ["change_memory"],
        supports_delegated_learning: true,
        idempotent: true,
        forget_targets: ["item"],
        forget_levels: ["delete_active"],
      }),
      cap("lifecycle", { idempotent: true }),
    ],
    encryption_at_rest: false,
  };
}

function ref(scope: Scope, name: string, revision: number | null): MemoryRef {
  return { service: SERVICE, scope, id: name, revision: revision === null ? null : String(revision) };
}

function catalogLine(e: Entry): string {
  return `${e.name} — ${e.description}`;
}

function entryItem(scope: Scope, e: Entry): RecallItem {
  return {
    reference: ref(scope, e.name, e.mtimeMs),
    content: { text: catalogLine(e) },
    sources: [],
    effective_at: null,
    metadata: { type: e.type },
  };
}

const tokens = (s: string) => Math.ceil(Buffer.byteLength(s) / 4);

function queryWords(q: string): string[] {
  return (q.toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? []).filter((w) => w.length > 0);
}

/** Scopes of the context, restricted to known namespaces, workspace first, one per namespace. */
function contextScopes(scopes: Scope[], filter: string[] | null = null): { ns: Namespace; scope: Scope }[] {
  const out: { ns: Namespace; scope: Scope }[] = [];
  for (const ns of ["workspace", "user"] as const) {
    if (filter && !filter.includes(ns)) continue;
    const scope = scopes.find((s) => s.namespace === ns);
    if (scope) out.push({ ns, scope });
  }
  return out;
}

export function recall(raw: unknown): Json {
  const req = parseRecall(raw);
  const words = queryWords(req.query);
  const rows: { scope: Scope; order: number; entry: Entry; matched: boolean }[] = [];
  let firstError: MemoryError | null = null;
  let succeeded = 0;
  const targets = contextScopes(req.context.scopes, req.scope_filter);
  targets.forEach(({ ns, scope }, order) => {
    try {
      const entries = listEntries(resolveDir(ns, false));
      succeeded++;
      for (const entry of entries) {
        const hay = `${entry.name} ${entry.description}`.toLowerCase();
        rows.push({ scope, order, entry, matched: words.some((w) => hay.includes(w)) });
      }
    } catch (e) {
      firstError ??= mapFsError(e);
    }
  });
  if (targets.length > 0 && succeeded === 0 && firstError) throw firstError;
  rows.sort((a, b) => Number(b.matched) - Number(a.matched) || a.order - b.order || (a.entry.name < b.entry.name ? -1 : 1));
  const items: RecallItem[] = [];
  let used = 0;
  let coverage = "complete";
  for (const row of rows) {
    const item = entryItem(row.scope, row.entry);
    const cost = tokens(item.content.text);
    if (items.length >= req.limit || used + cost > req.token_budget) {
      coverage = "partial";
      break;
    }
    items.push(item);
    used += cost;
  }
  return { items, used_tokens: used, coverage };
}

function truncateUtf8(s: string, maxBytes: number): string {
  const buf = Buffer.from(s, "utf8");
  if (buf.length <= maxBytes) return s;
  let end = maxBytes;
  while (end > 0 && (buf[end] & 0xc0) === 0x80) end--;
  return buf.subarray(0, end).toString("utf8");
}

export function inspect(raw: unknown): Json {
  const req = parseInspect(raw);
  const q = req.query;
  if (q.kind === "get") {
    const ns = asNamespace(q.ref.scope);
    if (!NAME_RE.test(q.ref.id)) throw new MemoryError("invalid_input");
    const dir = resolveDir(ns, false);
    const file = dir ? readFileSafe(filePath(dir, q.ref.id), READ_LIMIT_BYTES) : null;
    if (!file) return { items: [], next_cursor: "", state: "not_found" };
    if (q.ref.revision !== null && q.ref.revision !== String(file.mtimeMs)) throw new MemoryError("conflict");
    const parsed = parseMemory(file.text);
    // Otto limits item content to 8 KiB; a longer hand-edited file is cut and marked.
    const truncated = Buffer.byteLength(file.text) > MAX_ITEM_CONTENT_BYTES || file.size > READ_LIMIT_BYTES;
    const item: RecallItem = {
      reference: ref(q.ref.scope, q.ref.id, file.mtimeMs),
      content: { text: truncateUtf8(file.text, MAX_ITEM_CONTENT_BYTES) },
      sources: [],
      effective_at: null,
      metadata: { type: parsed.type, ...(truncated ? { truncated: "true" } : {}) },
    };
    return { items: [item], next_cursor: "", state: "ok" };
  }
  if (q.kind === "list") {
    const ns = asNamespace(q.scope);
    const all = listEntries(resolveDir(ns, false)).filter((e) => q.cursor === "" || e.name > q.cursor);
    const page = all.slice(0, q.limit);
    return {
      items: page.map((e) => entryItem(q.scope, e)),
      next_cursor: all.length > page.length ? page[page.length - 1].name : "",
      state: "ok",
    };
  }
  const parts: string[] = [];
  for (const { ns } of contextScopes(req.context.scopes)) {
    try {
      parts.push(`${ns}: ${listEntries(resolveDir(ns, false)).length} memories`);
    } catch (e) {
      parts.push(`${ns}: ${mapFsError(e).kind}`);
    }
  }
  return { items: [], next_cursor: "", state: parts.join(", ") };
}

function slug(line: string): string {
  const s = line
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
  return s || "memory";
}

function keyToName(key: string): string {
  const n = key.toLowerCase().replace(/[._]/g, "-").slice(0, 64).replace(/-+$/g, "");
  if (!NAME_RE.test(n)) throw new MemoryError("invalid_input");
  return n;
}

function receipt(requestId: string, outcome: Json, forgetCoverage: Json | null = null): Json {
  return {
    request_id: requestId,
    admission: "acknowledged",
    completion: "complete",
    visibility: "ready",
    items: [outcome],
    forget_coverage: forgetCoverage,
  };
}

export function remember(raw: unknown): Json {
  const req = parseRemember(raw);
  const scope = req.target ? req.target.scope : req.context.write_scope;
  if (!scope) throw new MemoryError("invalid_input");
  const ns = asNamespace(scope);
  if (req.text.trim() === "") throw new MemoryError("invalid_input");
  if (req.target && !NAME_RE.test(req.target.id)) throw new MemoryError("invalid_input");
  const dir = resolveDir(ns, true)!;
  return withLock(dir, () => {
    let name: string;
    if (req.target) name = req.target.id;
    else if (req.key) name = keyToName(req.key);
    else {
      const base = slug(firstLine(req.text));
      name = base;
      while (revisionOf(dir, name) !== null) {
        name = `${base.slice(0, 59).replace(/-+$/g, "")}-${crypto.randomBytes(2).toString("hex")}`;
      }
    }
    const previous = revisionOf(dir, name);
    const kind = req.metadata.kind;
    const existingType = previous !== null ? (parseMemory(readFileSafe(filePath(dir, name), 8192)?.text ?? "").type) : null;
    const type: MemoryType = kind !== undefined && isType(kind) ? kind : (existingType ?? "project");
    const description = normalizeDescription(req.metadata.reason ?? "") || normalizeDescription(firstLine(req.text)) || name;
    const revision = writeMemory(dir, name, description, type, req.text, previous);
    regenerateIndex(dir);
    return receipt(req.request_id, {
      reference: ref(scope, name, revision),
      state: "applied",
      reason: null,
    });
  });
}

export function forget(raw: unknown): Json {
  const req = parseForget(raw);
  const ns = asNamespace(req.target.scope);
  if (!NAME_RE.test(req.target.id)) throw new MemoryError("invalid_input");
  const coverage = { achieved: ["delete_active"], remaining: [] };
  const dir = resolveDir(ns, false);
  const removed = dir
    ? withLock(dir, () => {
        const done = deleteMemory(dir, req.target.id);
        if (done) regenerateIndex(dir);
        return done;
      })
    : false;
  return receipt(
    req.request_id,
    { reference: ref(req.target.scope, req.target.id, null), state: removed ? "applied" : "no_change", reason: null },
    coverage,
  );
}

export function lifecycle(raw: unknown): Json {
  const req = parseLifecycle(raw);
  const targets = contextScopes(req.context.scopes);
  let dirFailed = false;
  const dirs = targets.map(({ ns }) => {
    try {
      return resolveDir(ns, false);
    } catch {
      dirFailed = true;
      return null;
    }
  });
  const items = req.ids.map((id) => {
    const unknown = { id, state: "unknown", revision: null, replacement_id: null };
    if (!NAME_RE.test(id)) return unknown;
    let failed = dirFailed;
    for (const dir of dirs) {
      if (!dir) continue;
      try {
        const rev = revisionOf(dir, id);
        if (rev !== null) return { id, state: "active", revision: String(rev), replacement_id: null };
      } catch {
        failed = true;
      }
    }
    // "forgotten" only when every scope was read and none has the file.
    return failed ? unknown : { id, state: "forgotten", revision: null, replacement_id: null };
  });
  return { items };
}

export function handle(input: unknown): Json {
  if (typeof input !== "object" || input === null) throw new MemoryError("invalid_input");
  const o = input as Json;
  if (o.version !== 1) throw new MemoryError("invalid_input");
  switch (o.operation) {
    case "describe":
      return describe();
    case "recall":
      return recall(o.request);
    case "inspect":
      return inspect(o.request);
    case "remember":
      return remember(o.request);
    case "forget":
      return forget(o.request);
    case "lifecycle":
      return lifecycle(o.request);
    case "observe":
    default:
      throw new MemoryError("unsupported");
  }
}
