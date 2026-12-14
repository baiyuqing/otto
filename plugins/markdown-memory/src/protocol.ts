// Wire types and runtime validation for the Otto memory command protocol.
// The JSON forms mirror crates/core/src/memory/memory_types.rs (serde, snake_case,
// externally tagged enums).

export type ErrorKind =
  | "invalid_input"
  | "unauthorized"
  | "unsupported"
  | "conflict"
  | "rejected"
  | "unavailable"
  | "rate_limited"
  | "outcome_unknown"
  | "canceled"
  | "closed";

export class MemoryError extends Error {
  constructor(public readonly kind: ErrorKind) {
    super(kind);
  }
}

export const SERVICE = "markdown-memory";

export type Namespace = "user" | "workspace";

export interface Scope {
  namespace: string;
  id: string;
}

export interface MemoryContext {
  principal: string;
  scopes: Scope[];
  write_scope: Scope | null;
}

export interface MemoryRef {
  service: string;
  scope: Scope;
  id: string;
  revision: string | null;
}

export interface RecallItem {
  reference: MemoryRef | null;
  content: { text: string };
  sources: [];
  effective_at: null;
  metadata: Record<string, string>;
}

export interface RecallRequest {
  scope_filter: string[] | null;
  context: MemoryContext;
  query: string;
  limit: number;
  token_budget: number;
}

export type InspectQuery =
  | { kind: "get"; ref: MemoryRef }
  | { kind: "list"; scope: Scope; limit: number; cursor: string }
  | { kind: "status" };

export interface InspectRequest {
  context: MemoryContext;
  query: InspectQuery;
}

export interface RememberRequest {
  key: string | null;
  context: MemoryContext;
  request_id: string;
  text: string;
  target: MemoryRef | null;
  metadata: Record<string, string>;
}

export interface ForgetRequest {
  context: MemoryContext;
  request_id: string;
  target: MemoryRef;
}

export interface LifecycleRequest {
  context: MemoryContext;
  ids: string[];
}

const invalid = () => new MemoryError("invalid_input");

function obj(v: unknown): Record<string, unknown> {
  if (typeof v !== "object" || v === null || Array.isArray(v)) throw invalid();
  return v as Record<string, unknown>;
}
function str(v: unknown): string {
  if (typeof v !== "string") throw invalid();
  return v;
}
function optStr(v: unknown): string | null {
  return v === undefined || v === null ? null : str(v);
}
function uint(v: unknown): number {
  if (typeof v !== "number" || !Number.isInteger(v) || v < 0) throw invalid();
  return v;
}
function arr(v: unknown): unknown[] {
  if (!Array.isArray(v)) throw invalid();
  return v;
}

export function parseScope(v: unknown): Scope {
  const o = obj(v);
  return { namespace: str(o.namespace), id: str(o.id) };
}

export function parseContext(v: unknown): MemoryContext {
  const o = obj(v);
  const ws = o.write_scope;
  return {
    principal: str(o.principal),
    scopes: arr(o.scopes).map(parseScope),
    write_scope: ws === undefined || ws === null ? null : parseScope(ws),
  };
}

export function parseRef(v: unknown): MemoryRef {
  const o = obj(v);
  return {
    service: str(o.service),
    scope: parseScope(o.scope),
    id: str(o.id),
    revision: optStr(o.revision),
  };
}

export function parseRecall(v: unknown): RecallRequest {
  const o = obj(v);
  const filter = o.scope_filter;
  return {
    scope_filter: filter === undefined || filter === null ? null : arr(filter).map(str),
    context: parseContext(o.context),
    query: str(o.query),
    limit: uint(o.limit),
    token_budget: uint(o.token_budget),
  };
}

export function parseInspect(v: unknown): InspectRequest {
  const o = obj(v);
  const context = parseContext(o.context);
  const q = o.query;
  if (q === "status") return { context, query: { kind: "status" } };
  const qo = obj(q);
  if (qo.get !== undefined) return { context, query: { kind: "get", ref: parseRef(qo.get) } };
  if (qo.list !== undefined) {
    const l = obj(qo.list);
    return {
      context,
      query: { kind: "list", scope: parseScope(l.scope), limit: uint(l.limit), cursor: str(l.cursor) },
    };
  }
  throw invalid();
}

export function parseRemember(v: unknown): RememberRequest {
  const o = obj(v);
  const content = obj(o.content);
  if (content.text === undefined) throw invalid();
  const metadata: Record<string, string> = {};
  if (o.metadata !== undefined && o.metadata !== null) {
    for (const [k, val] of Object.entries(obj(o.metadata))) metadata[k] = str(val);
  }
  return {
    key: optStr(o.key),
    context: parseContext(o.context),
    request_id: str(o.request_id),
    text: str(content.text),
    target: o.target === undefined || o.target === null ? null : parseRef(o.target),
    metadata,
  };
}

export function parseForget(v: unknown): ForgetRequest {
  const o = obj(v);
  const target = obj(o.target);
  if (target.item === undefined) throw new MemoryError("unsupported");
  if (o.coverage !== "delete_active") throw new MemoryError("unsupported");
  return {
    context: parseContext(o.context),
    request_id: str(o.request_id),
    target: parseRef(target.item),
  };
}

export function parseLifecycle(v: unknown): LifecycleRequest {
  const o = obj(v);
  return { context: parseContext(o.context), ids: arr(o.ids).map(str) };
}

export function asNamespace(scope: Scope): Namespace {
  if (scope.namespace === "user" || scope.namespace === "workspace") return scope.namespace;
  throw new MemoryError("unsupported");
}

/** Stdout limit of the protocol is 64 KiB. */
export const MAX_STDOUT_BYTES = 64 * 1024;
