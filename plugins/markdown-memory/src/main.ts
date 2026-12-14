// Entry point: one JSON request on stdin, one JSON response on stdout, exit 0.
import * as fs from "node:fs";
import { MAX_STDOUT_BYTES, MemoryError, type ErrorKind } from "./protocol";
import { handle } from "./operations";

function errorKind(e: unknown): ErrorKind {
  if (e instanceof MemoryError) return e.kind;
  if (e instanceof SyntaxError) return "invalid_input";
  return "unavailable";
}

function run(): string {
  try {
    const input: unknown = JSON.parse(fs.readFileSync(0, "utf8"));
    const out = JSON.stringify({ result: handle(input) });
    if (Buffer.byteLength(out) > MAX_STDOUT_BYTES) throw new MemoryError("unavailable");
    return out;
  } catch (e) {
    return JSON.stringify({ error: { kind: errorKind(e) } });
  }
}

process.stdout.write(run() + "\n");
