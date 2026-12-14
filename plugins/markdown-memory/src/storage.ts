// File storage: directory resolution, safe reads and writes, lock, index.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as crypto from "node:crypto";
import { MemoryError, type Namespace } from "./protocol";
import { parseMemory, serializeMemory, type MemoryType } from "./frontmatter";

const C = fs.constants;

export const MAX_FILE_BYTES = 32 * 1024;
export const NAME_RE = /^[a-z0-9-]{1,64}$/;
export const INDEX_FILE = "MEMORY.md";
export const LOCK_FILE = ".markdown-memory.lock";
export const LOCK_WAIT_MS = 2000;
export const LOCK_STALE_MS = 30_000;
const HEAD_BYTES = 8 * 1024;

export interface Entry {
  name: string;
  description: string;
  type: MemoryType;
  /** File mtime in milliseconds, the revision. */
  mtimeMs: number;
}

export function mapFsError(e: unknown): MemoryError {
  if (e instanceof MemoryError) return e;
  const code = (e as NodeJS.ErrnoException | undefined)?.code;
  if (code === "ELOOP") return new MemoryError("rejected");
  return new MemoryError("unavailable");
}

function errno(e: unknown): string | undefined {
  return (e as NodeJS.ErrnoException | undefined)?.code;
}

function baseDirs(ns: Namespace): { dotOtto: string; dir: string } {
  // os.homedir() caches HOME in Bun, so read the variable first.
  const root = ns === "user" ? process.env.HOME || os.homedir() : process.cwd();
  const dotOtto = path.join(root, ".otto");
  return { dotOtto, dir: path.join(dotOtto, "memory") };
}

/** Returns true when the path exists as a real directory, false when absent. Throws `rejected` for symlinks and non-directories. */
function checkDirectory(p: string, create: boolean): boolean {
  for (let attempt = 0; attempt < 2; attempt++) {
    let st: fs.Stats;
    try {
      st = fs.lstatSync(p);
    } catch (e) {
      if (errno(e) !== "ENOENT") throw mapFsError(e);
      if (!create) return false;
      try {
        fs.mkdirSync(p, { mode: 0o700 });
        return true;
      } catch (e2) {
        if (errno(e2) === "EEXIST") continue;
        throw mapFsError(e2);
      }
    }
    if (st.isSymbolicLink() || !st.isDirectory()) throw new MemoryError("rejected");
    return true;
  }
  throw new MemoryError("unavailable");
}

/**
 * Resolves the memory directory of a namespace. Returns null when it does not
 * exist and `create` is false.
 */
export function resolveDir(ns: Namespace, create: boolean): string | null {
  const { dotOtto, dir } = baseDirs(ns);
  if (!checkDirectory(dotOtto, create)) return null;
  if (!checkDirectory(dir, create)) return null;
  if (create && ns === "workspace") ensureGitignore(dir);
  return dir;
}

function ensureGitignore(dir: string): void {
  const p = path.join(dir, ".gitignore");
  try {
    const fd = fs.openSync(p, C.O_WRONLY | C.O_CREAT | C.O_EXCL | C.O_NOFOLLOW, 0o600);
    try {
      fs.writeSync(fd, "*\n");
    } finally {
      fs.closeSync(fd);
    }
  } catch (e) {
    if (errno(e) === "EEXIST") return;
    throw mapFsError(e);
  }
}

export interface FileRead {
  text: string;
  size: number;
  mtimeMs: number;
}

/** Reads at most `max` bytes. Null when the file is absent. Symlinks are `rejected`. */
export function readFileSafe(file: string, max: number): FileRead | null {
  let fd: number;
  try {
    fd = fs.openSync(file, C.O_RDONLY | C.O_NOFOLLOW);
  } catch (e) {
    if (errno(e) === "ENOENT") return null;
    throw mapFsError(e);
  }
  try {
    const st = fs.fstatSync(fd);
    if (!st.isFile()) throw new MemoryError("rejected");
    const len = Math.min(st.size, max);
    const buf = Buffer.alloc(len);
    let off = 0;
    while (off < len) {
      const n = fs.readSync(fd, buf, off, len - off, off);
      if (n === 0) break;
      off += n;
    }
    return { text: buf.subarray(0, off).toString("utf8"), size: st.size, mtimeMs: Math.floor(st.mtimeMs) };
  } catch (e) {
    throw mapFsError(e);
  } finally {
    fs.closeSync(fd);
  }
}

export function filePath(dir: string, name: string): string {
  if (!NAME_RE.test(name)) throw new MemoryError("invalid_input");
  return path.join(dir, `${name}.md`);
}

/** Returns the revision (mtime ms) or null when the file does not exist. */
export function revisionOf(dir: string, name: string): number | null {
  try {
    const st = fs.lstatSync(filePath(dir, name));
    if (st.isSymbolicLink() || !st.isFile()) throw new MemoryError("rejected");
    return Math.floor(st.mtimeMs);
  } catch (e) {
    if (errno(e) === "ENOENT") return null;
    throw mapFsError(e);
  }
}

export function readEntry(dir: string, name: string): Entry | null {
  const r = readFileSafe(filePath(dir, name), HEAD_BYTES);
  if (!r) return null;
  const parsed = parseMemory(r.text);
  return { name, description: parsed.description || name, type: parsed.type, mtimeMs: r.mtimeMs };
}

/** Memory entries of a directory sorted by name. Unreadable or non-conforming files are skipped. */
export function listEntries(dir: string | null): Entry[] {
  if (!dir) return [];
  let dirents: fs.Dirent[];
  try {
    dirents = fs.readdirSync(dir, { withFileTypes: true });
  } catch (e) {
    if (errno(e) === "ENOENT") return [];
    throw mapFsError(e);
  }
  const out: Entry[] = [];
  for (const d of dirents) {
    if (!d.isFile() || !d.name.endsWith(".md") || d.name === INDEX_FILE) continue;
    const name = d.name.slice(0, -3);
    if (!NAME_RE.test(name)) continue;
    try {
      const entry = readEntry(dir, name);
      if (entry) out.push(entry);
    } catch {
      // A file that cannot be read safely is not listed.
    }
  }
  out.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  return out;
}

function sleepMs(ms: number): void {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

/** Runs `fn` while holding the directory lock. */
export function withLock<T>(dir: string, fn: () => T): T {
  const lock = path.join(dir, LOCK_FILE);
  const deadline = Date.now() + LOCK_WAIT_MS;
  for (;;) {
    try {
      const fd = fs.openSync(lock, C.O_WRONLY | C.O_CREAT | C.O_EXCL | C.O_NOFOLLOW, 0o600);
      fs.closeSync(fd);
      break;
    } catch (e) {
      if (errno(e) !== "EEXIST") throw mapFsError(e);
    }
    try {
      const st = fs.lstatSync(lock);
      if (Date.now() - st.mtimeMs > LOCK_STALE_MS) {
        fs.unlinkSync(lock);
        continue;
      }
    } catch (e) {
      if (errno(e) === "ENOENT") continue;
      throw mapFsError(e);
    }
    if (Date.now() >= deadline) throw new MemoryError("unavailable");
    sleepMs(25);
  }
  try {
    return fn();
  } finally {
    try {
      fs.unlinkSync(lock);
    } catch {
      // Already removed.
    }
  }
}

/** Writes `data` to a temp file in the same directory and renames it to `target`. Rejects symlink targets. */
export function atomicWrite(dir: string, target: string, data: string): void {
  try {
    const st = fs.lstatSync(target);
    if (st.isSymbolicLink() || !st.isFile()) throw new MemoryError("rejected");
  } catch (e) {
    if (errno(e) !== "ENOENT") throw mapFsError(e);
  }
  const tmp = path.join(dir, `.tmp-${process.pid}-${crypto.randomBytes(4).toString("hex")}`);
  try {
    const fd = fs.openSync(tmp, C.O_WRONLY | C.O_CREAT | C.O_EXCL | C.O_NOFOLLOW, 0o600);
    try {
      fs.writeSync(fd, data);
      fs.fsyncSync(fd);
    } finally {
      fs.closeSync(fd);
    }
    fs.renameSync(tmp, target);
  } catch (e) {
    try {
      fs.unlinkSync(tmp);
    } catch {
      // Temp file was never created or already renamed.
    }
    throw mapFsError(e);
  }
}

/** Regenerates MEMORY.md: one line per memory, sorted by name. */
export function regenerateIndex(dir: string): void {
  const lines = listEntries(dir).map((e) => `- [${e.name}](${e.name}.md) — ${e.description}`);
  atomicWrite(dir, path.join(dir, INDEX_FILE), lines.length ? lines.join("\n") + "\n" : "");
}

/**
 * Writes a memory file. Returns the new revision. The revision is made larger
 * than `previousMs` so a rewrite within the same millisecond still counts as an update.
 */
export function writeMemory(
  dir: string,
  name: string,
  description: string,
  type: MemoryType,
  body: string,
  previousMs: number | null,
): number {
  const data = serializeMemory(name, description, type, body);
  if (Buffer.byteLength(data) > MAX_FILE_BYTES) throw new MemoryError("invalid_input");
  const target = filePath(dir, name);
  atomicWrite(dir, target, data);
  let rev = Math.floor(fs.lstatSync(target).mtimeMs);
  if (previousMs !== null && rev <= previousMs) {
    rev = previousMs + 1;
    const t = new Date(rev);
    fs.utimesSync(target, t, t);
  }
  return rev;
}

/** Deletes a memory file. Returns false when it did not exist. */
export function deleteMemory(dir: string, name: string): boolean {
  const target = filePath(dir, name);
  if (revisionOf(dir, name) === null) return false;
  try {
    fs.unlinkSync(target);
    return true;
  } catch (e) {
    if (errno(e) === "ENOENT") return false;
    throw mapFsError(e);
  }
}
