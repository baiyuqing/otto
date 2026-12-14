import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { handle } from "../src/operations";
import { MemoryError } from "../src/protocol";

export interface Env {
  home: string;
  ws: string;
  userDir: string;
  wsDir: string;
  cleanup: () => void;
}

const originalHome = process.env.HOME;
const originalCwd = process.cwd();

/** Creates temp HOME and workspace and points the process at them. */
export function setup(): Env {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "mdmem-")));
  const home = path.join(root, "home");
  const ws = path.join(root, "ws");
  fs.mkdirSync(home);
  fs.mkdirSync(ws);
  process.env.HOME = home;
  process.chdir(ws);
  return {
    home,
    ws,
    userDir: path.join(home, ".otto", "memory"),
    wsDir: path.join(ws, ".otto", "memory"),
    cleanup() {
      process.chdir(originalCwd);
      if (originalHome === undefined) delete process.env.HOME;
      else process.env.HOME = originalHome;
      fs.rmSync(root, { recursive: true, force: true });
    },
  };
}

export const USER = { namespace: "user", id: "local" };
export const WORKSPACE = { namespace: "workspace", id: "ws-1" };

export function context(scopes = [WORKSPACE, USER], writeScope: unknown = null) {
  return {
    principal: "local-user",
    scopes,
    write_scope: writeScope,
    workspace_id: "ws-1",
    session_id: "s-1",
    task_id: null,
    origin: "model",
  };
}

export function call(operation: string, request?: unknown): any {
  return handle({ version: 1, operation, ...(request === undefined ? {} : { request }) });
}

export function errorKind(fn: () => unknown): string {
  try {
    fn();
  } catch (e) {
    if (e instanceof MemoryError) return e.kind;
    throw e;
  }
  return "none";
}

let counter = 0;
export function remember(
  scope: { namespace: string; id: string },
  text: string,
  extra: { key?: string; metadata?: Record<string, string>; target?: unknown } = {},
): any {
  return call("remember", {
    key: extra.key ?? null,
    context: context([scope], scope),
    request_id: `req-${++counter}`,
    content: { text },
    target: extra.target ?? null,
    metadata: extra.metadata ?? {},
  });
}

export function recall(query = "", limit = 12, token_budget = 2000, scope_filter: string[] | null = null): any {
  return call("recall", { scope_filter, context: context(), query, limit, token_budget });
}
