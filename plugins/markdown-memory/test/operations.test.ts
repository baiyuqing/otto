import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { USER, WORKSPACE, call, context, errorKind, recall, remember, setup, type Env } from "./helpers";
import { LOCK_FILE } from "../src/storage";

let env: Env;
beforeEach(() => {
  env = setup();
});
afterEach(() => env.cleanup());

const mtime = (p: string) => Math.floor(fs.lstatSync(p).mtimeMs);

test("HOME is the user directory root", () => {
  expect(process.env.HOME || os.homedir()).toBe(env.home);
});

describe("describe", () => {
  test("declares five capabilities", () => {
    const d = call("describe");
    expect(d.identity).toBe("markdown-memory");
    expect(d.version).toBe(1);
    expect(d.encryption_at_rest).toBe(false);
    const ops = d.capabilities.map((c: any) => c.operation);
    expect(ops).toEqual(["recall", "inspect", "remember", "forget", "lifecycle"]);
    const forget = d.capabilities.find((c: any) => c.operation === "forget");
    expect(forget.forget_targets).toEqual(["item"]);
    expect(forget.forget_levels).toEqual(["delete_active"]);
    expect(forget.supports_delegated_learning).toBe(true);
    expect(d.capabilities.find((c: any) => c.operation === "recall").effects).toEqual([]);
  });

  test("observe and unknown operations are unsupported", () => {
    expect(errorKind(() => call("observe", {}))).toBe("unsupported");
    expect(errorKind(() => call("bogus"))).toBe("unsupported");
  });
});

describe("remember", () => {
  test("user scope writes ~/.otto/memory with frontmatter and MEMORY.md", () => {
    const r = remember(USER, "Prefer local branches\nmerge into main", {
      metadata: { reason: "branch workflow", kind: "feedback" },
    });
    expect(r.admission).toBe("acknowledged");
    expect(r.completion).toBe("complete");
    expect(r.visibility).toBe("ready");
    const item = r.items[0];
    expect(item.state).toBe("applied");
    expect(item.reference).toMatchObject({ service: "markdown-memory", scope: USER, id: "prefer-local-branches" });
    const file = path.join(env.userDir, "prefer-local-branches.md");
    expect(fs.readFileSync(file, "utf8")).toBe(
      "---\nname: prefer-local-branches\ndescription: branch workflow\ntype: feedback\n---\n\nPrefer local branches\nmerge into main\n",
    );
    expect(item.reference.revision).toBe(String(mtime(file)));
    expect(fs.readFileSync(path.join(env.userDir, "MEMORY.md"), "utf8")).toBe(
      "- [prefer-local-branches](prefer-local-branches.md) — branch workflow\n",
    );
    expect(fs.statSync(env.userDir).mode & 0o777).toBe(0o700);
  });

  test("workspace scope writes under cwd and creates .gitignore", () => {
    remember(WORKSPACE, "Build with make");
    expect(fs.existsSync(path.join(env.wsDir, "build-with-make.md"))).toBe(true);
    expect(fs.readFileSync(path.join(env.wsDir, ".gitignore"), "utf8")).toBe("*\n");
    expect(fs.existsSync(path.join(env.userDir))).toBe(false);
  });

  test("user directory gets no .gitignore", () => {
    remember(USER, "A note");
    expect(fs.existsSync(path.join(env.userDir, ".gitignore"))).toBe(false);
  });

  test("key becomes the name and a second write overwrites", () => {
    const a = remember(USER, "first", { key: "editor.theme" });
    const b = remember(USER, "second", { key: "editor.theme" });
    expect(a.items[0].reference.id).toBe("editor-theme");
    expect(b.items[0].reference.id).toBe("editor-theme");
    expect(fs.readFileSync(path.join(env.userDir, "editor-theme.md"), "utf8")).toContain("second");
    expect(Number(b.items[0].reference.revision)).toBeGreaterThan(Number(a.items[0].reference.revision));
  });

  test("slug collision gets a 4 hex suffix", () => {
    remember(USER, "Same title");
    const r = remember(USER, "Same title");
    expect(r.items[0].reference.id).toMatch(/^same-title-[0-9a-f]{4}$/);
  });

  test("target overwrites that record and keeps its type when kind is absent", () => {
    const a = remember(USER, "orig", { metadata: { kind: "reference" } });
    const target = a.items[0].reference;
    const b = remember(USER, "changed", { target });
    expect(b.items[0].reference.id).toBe(target.id);
    expect(fs.readFileSync(path.join(env.userDir, `${target.id}.md`), "utf8")).toContain("type: reference");
    expect(fs.readFileSync(path.join(env.userDir, `${target.id}.md`), "utf8")).toContain("changed");
  });

  test("unknown kind falls back to project", () => {
    remember(USER, "x", { key: "k", metadata: { kind: "weird" } });
    expect(fs.readFileSync(path.join(env.userDir, "k.md"), "utf8")).toContain("type: project");
  });

  test("description is one line of at most 150 characters", () => {
    remember(USER, "body", { key: "k", metadata: { reason: "a\nb " + "x".repeat(300) } });
    const text = fs.readFileSync(path.join(env.userDir, "k.md"), "utf8");
    const desc = /^description: (.*)$/m.exec(text)![1];
    expect(desc.startsWith("a b ")).toBe(true);
    expect(Array.from(desc).length).toBe(150);
  });

  test("description with a colon is double-quoted and round-trips", () => {
    remember(USER, "body", { key: "k", metadata: { reason: 'say "hi": now' } });
    const rec = recall();
    expect(rec.items[0].content.text).toBe('k — say "hi": now');
  });

  test("content over 32 KiB is invalid_input and writes nothing", () => {
    const big = "x".repeat(32 * 1024);
    expect(errorKind(() => remember(USER, big))).toBe("invalid_input");
    expect(fs.existsSync(path.join(env.userDir, "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx.md"))).toBe(false);
  });

  test("content just under the limit succeeds", () => {
    expect(remember(USER, "x".repeat(32 * 1024 - 200), { key: "k" }).items[0].state).toBe("applied");
  });

  test("blank content, missing write scope and resource content are invalid_input", () => {
    expect(errorKind(() => remember(USER, "   "))).toBe("invalid_input");
    expect(
      errorKind(() =>
        call("remember", { key: null, context: context([USER], null), request_id: "r", content: { text: "x" }, target: null, metadata: {} }),
      ),
    ).toBe("invalid_input");
    expect(
      errorKind(() =>
        call("remember", {
          key: null,
          context: context([USER], USER),
          request_id: "r",
          content: { resource: { uri: "u", media_type: "t" } },
          target: null,
          metadata: {},
        }),
      ),
    ).toBe("invalid_input");
  });

  test("unknown namespace is unsupported", () => {
    expect(errorKind(() => remember({ namespace: "team", id: "x" }, "x"))).toBe("unsupported");
  });

  test("MEMORY.md is regenerated sorted by name", () => {
    remember(USER, "z body", { key: "zeta", metadata: { reason: "last" } });
    remember(USER, "a body", { key: "alpha", metadata: { reason: "first" } });
    remember(USER, "m body", { key: "mid", metadata: { reason: "middle" } });
    expect(fs.readFileSync(path.join(env.userDir, "MEMORY.md"), "utf8")).toBe(
      "- [alpha](alpha.md) — first\n- [mid](mid.md) — middle\n- [zeta](zeta.md) — last\n",
    );
  });
});

describe("recall", () => {
  test("empty directories give empty complete result", () => {
    expect(recall()).toEqual({ items: [], used_tokens: 0, coverage: "complete" });
  });

  test("workspace entries come before user entries and scopes are echoed", () => {
    remember(USER, "u", { key: "aaa", metadata: { reason: "user one" } });
    remember(WORKSPACE, "w", { key: "zzz", metadata: { reason: "workspace one" } });
    const r = recall();
    expect(r.items.map((i: any) => i.reference.id)).toEqual(["zzz", "aaa"]);
    expect(r.items[0].reference.scope).toEqual(WORKSPACE);
    expect(r.items[1].reference.scope).toEqual(USER);
    expect(r.items[0].content).toEqual({ text: "zzz — workspace one" });
    expect(r.items[0].metadata).toEqual({ type: "project" });
    expect(r.items[0].sources).toEqual([]);
    expect(r.coverage).toBe("complete");
  });

  test("query-matched entries are ordered first", () => {
    remember(WORKSPACE, "w", { key: "alpha", metadata: { reason: "nothing relevant" } });
    remember(USER, "u", { key: "beta", metadata: { reason: "deploy checklist" } });
    const r = recall("Deploy steps");
    expect(r.items.map((i: any) => i.reference.id)).toEqual(["beta", "alpha"]);
  });

  test("scope_filter restricts scopes", () => {
    remember(USER, "u", { key: "u1" });
    remember(WORKSPACE, "w", { key: "w1" });
    expect(recall("", 12, 2000, ["user"]).items.map((i: any) => i.reference.id)).toEqual(["u1"]);
  });

  test("limit truncation gives partial coverage", () => {
    for (const k of ["a1", "a2", "a3"]) remember(USER, "x", { key: k });
    const r = recall("", 2, 2000);
    expect(r.items.length).toBe(2);
    expect(r.coverage).toBe("partial");
    const all = recall("", 3, 2000);
    expect(all.items.length).toBe(3);
    expect(all.coverage).toBe("complete");
  });

  test("token_budget truncation gives partial coverage and used_tokens within budget", () => {
    for (const k of ["a1", "a2", "a3"]) remember(USER, "x", { key: k, metadata: { reason: "d".repeat(100) } });
    // each line is "a1 — " + 100 chars = 2 + 5 bytes (em dash is 3 bytes) -> about 109 bytes, 28 tokens
    const r = recall("", 12, 60);
    expect(r.items.length).toBe(2);
    expect(r.used_tokens).toBeLessThanOrEqual(60);
    expect(r.coverage).toBe("partial");
    const none = recall("", 12, 1);
    expect(none.items).toEqual([]);
    expect(none.coverage).toBe("partial");
  });

  test("missing frontmatter falls back to file name and first line", () => {
    fs.mkdirSync(env.userDir, { recursive: true });
    fs.writeFileSync(path.join(env.userDir, "hand-note.md"), "\n# Hand written\nmore\n");
    const r = recall();
    expect(r.items[0].reference.id).toBe("hand-note");
    expect(r.items[0].content.text).toBe("hand-note — Hand written");
    expect(r.items[0].metadata.type).toBe("project");
  });

  test("invalid frontmatter falls back without error", () => {
    fs.mkdirSync(env.userDir, { recursive: true });
    fs.writeFileSync(path.join(env.userDir, "bad.md"), '---\nname bad\ndescription: "unterminated\n---\nfirst body line\n');
    fs.writeFileSync(path.join(env.userDir, "bad2.md"), "---\ndescription: x\nno closing fence\n");
    const r = recall();
    expect(r.items.map((i: any) => i.content.text)).toEqual(["bad — ---", "bad2 — ---"]);
  });

  test("valid frontmatter without description uses first body line", () => {
    fs.mkdirSync(env.userDir, { recursive: true });
    fs.writeFileSync(path.join(env.userDir, "nodesc.md"), "---\nname: nodesc\ntype: user\n---\n\nBody first line\n");
    const r = recall();
    expect(r.items[0].content.text).toBe("nodesc — Body first line");
    expect(r.items[0].metadata.type).toBe("user");
  });

  test("files with non-conforming names, MEMORY.md and other files are not listed", () => {
    fs.mkdirSync(env.userDir, { recursive: true });
    fs.writeFileSync(path.join(env.userDir, "Has Space.md"), "x");
    fs.writeFileSync(path.join(env.userDir, "UPPER.md"), "x");
    fs.writeFileSync(path.join(env.userDir, "MEMORY.md"), "- [x](x.md) — x\n");
    fs.writeFileSync(path.join(env.userDir, "notes.txt"), "x");
    expect(recall().items).toEqual([]);
  });

  test("symlinked memory directory is rejected", () => {
    const target = path.join(env.ws, "elsewhere");
    fs.mkdirSync(target);
    fs.mkdirSync(path.join(env.ws, ".otto"));
    fs.symlinkSync(target, env.wsDir);
    // recall tolerates one bad scope while another works
    remember(USER, "u", { key: "u1" });
    expect(recall().items.map((i: any) => i.reference.id)).toEqual(["u1"]);
    // remember to the bad scope is rejected
    expect(errorKind(() => remember(WORKSPACE, "w"))).toBe("rejected");
    // when every scope fails recall reports the error
    expect(errorKind(() => call("recall", { scope_filter: null, context: context([WORKSPACE]), query: "", limit: 5, token_budget: 100 }))).toBe("rejected");
  });

  test("symlinked .otto parent is rejected", () => {
    const target = path.join(env.ws, "elsewhere");
    fs.mkdirSync(path.join(target, "memory"), { recursive: true });
    fs.symlinkSync(target, path.join(env.ws, ".otto"));
    expect(errorKind(() => remember(WORKSPACE, "w"))).toBe("rejected");
    expect(fs.readdirSync(path.join(target, "memory"))).toEqual([]);
  });

  test("symlinked memory file is rejected on write and skipped on list", () => {
    remember(USER, "u", { key: "real" });
    const outside = path.join(env.ws, "outside.md");
    fs.writeFileSync(outside, "secret");
    fs.symlinkSync(outside, path.join(env.userDir, "link.md"));
    expect(recall().items.map((i: any) => i.reference.id)).toEqual(["real"]);
    expect(errorKind(() => remember(USER, "new", { key: "link" }))).toBe("rejected");
    expect(fs.readFileSync(outside, "utf8")).toBe("secret");
  });

  test("old store subdirectories and files are never touched", () => {
    fs.mkdirSync(env.userDir, { recursive: true });
    for (const d of ["records", "candidates", "history", "snapshots", "tombstones", "workspaces", ".otto"]) {
      fs.mkdirSync(path.join(env.userDir, d));
      fs.writeFileSync(path.join(env.userDir, d, "inner.md"), "---\nname: inner\n---\nold");
    }
    fs.writeFileSync(path.join(env.userDir, "identity.json"), '{"id":1}');
    fs.writeFileSync(path.join(env.userDir, ".lock"), "old-lock");
    const snapshot = () => {
      const out: Record<string, string> = {};
      const walk = (p: string) => {
        for (const e of fs.readdirSync(p, { withFileTypes: true })) {
          const f = path.join(p, e.name);
          if (e.isDirectory()) walk(f);
          else if (e.name !== "MEMORY.md" && !f.endsWith("mem-new.md")) out[f] = `${fs.readFileSync(f, "utf8")}|${mtime(f)}`;
        }
      };
      walk(env.userDir);
      return out;
    };
    const before = snapshot();
    expect(recall().items).toEqual([]);
    remember(USER, "new", { key: "mem-new" });
    const id = remember(USER, "other", { key: "other" }).items[0].reference;
    call("forget", { context: context([USER], null), request_id: "f", target: { item: id }, coverage: "delete_active" });
    expect(snapshot()).toEqual(before);
    expect(fs.existsSync(path.join(env.userDir, LOCK_FILE))).toBe(false);
  });
});

describe("inspect", () => {
  test("get returns whole file and checks revision", () => {
    const r = remember(USER, "Body text", { key: "doc", metadata: { reason: "d" } });
    const ref = r.items[0].reference;
    const res = call("inspect", { context: context(), query: { get: ref } });
    expect(res.state).toBe("ok");
    expect(res.items[0].content.text).toBe(fs.readFileSync(path.join(env.userDir, "doc.md"), "utf8"));
    expect(res.items[0].reference).toEqual(ref);
    expect(res.next_cursor).toBe("");
    // revision omitted is accepted
    const noRev = call("inspect", { context: context(), query: { get: { ...ref, revision: null } } });
    expect(noRev.items.length).toBe(1);
    // stale revision conflicts
    expect(errorKind(() => call("inspect", { context: context(), query: { get: { ...ref, revision: "1" } } }))).toBe("conflict");
  });

  test("get of a missing record returns no items", () => {
    const res = call("inspect", {
      context: context(),
      query: { get: { service: "markdown-memory", scope: USER, id: "nope", revision: null } },
    });
    expect(res.items).toEqual([]);
  });

  test("get with an invalid id is invalid_input", () => {
    expect(
      errorKind(() =>
        call("inspect", { context: context(), query: { get: { service: "markdown-memory", scope: USER, id: "../x", revision: null } } }),
      ),
    ).toBe("invalid_input");
  });

  test("get cuts content to 8 KiB and marks it", () => {
    fs.mkdirSync(env.userDir, { recursive: true });
    fs.writeFileSync(path.join(env.userDir, "big.md"), "---\nname: big\ndescription: d\ntype: user\n---\n\n" + "é".repeat(10000));
    const res = call("inspect", {
      context: context(),
      query: { get: { service: "markdown-memory", scope: USER, id: "big", revision: null } },
    });
    expect(Buffer.byteLength(res.items[0].content.text)).toBeLessThanOrEqual(8192);
    expect(res.items[0].metadata.truncated).toBe("true");
  });

  test("list paginates by name with cursor", () => {
    for (const k of ["c", "a", "d", "b"]) remember(USER, "x", { key: k });
    const p1 = call("inspect", { context: context(), query: { list: { scope: USER, limit: 3, cursor: "" } } });
    expect(p1.items.map((i: any) => i.reference.id)).toEqual(["a", "b", "c"]);
    expect(p1.next_cursor).toBe("c");
    const p2 = call("inspect", { context: context(), query: { list: { scope: USER, limit: 3, cursor: p1.next_cursor } } });
    expect(p2.items.map((i: any) => i.reference.id)).toEqual(["d"]);
    expect(p2.next_cursor).toBe("");
    expect(p2.items[0].reference.scope).toEqual(USER);
  });

  test("status counts both scopes", () => {
    remember(USER, "x", { key: "a" });
    remember(USER, "x", { key: "b" });
    remember(WORKSPACE, "x", { key: "c" });
    const res = call("inspect", { context: context(), query: "status" });
    expect(res.items).toEqual([]);
    expect(res.state).toBe("workspace: 1 memories, user: 2 memories");
  });
});

describe("forget", () => {
  test("deletes the file and regenerates MEMORY.md", () => {
    const keep = remember(USER, "x", { key: "keep", metadata: { reason: "kept" } });
    const gone = remember(USER, "x", { key: "gone" }).items[0].reference;
    const r = call("forget", { context: context([USER], null), request_id: "f1", target: { item: gone }, coverage: "delete_active" });
    expect(r.items[0].state).toBe("applied");
    expect(r.forget_coverage).toEqual({ achieved: ["delete_active"], remaining: [] });
    expect(r.completion).toBe("complete");
    expect(fs.existsSync(path.join(env.userDir, "gone.md"))).toBe(false);
    expect(fs.readFileSync(path.join(env.userDir, "MEMORY.md"), "utf8")).toBe("- [keep](keep.md) — kept\n");
    expect(keep.items[0].state).toBe("applied");
  });

  test("forgetting a missing record is no_change", () => {
    const r = call("forget", {
      context: context([USER], null),
      request_id: "f2",
      target: { item: { service: "markdown-memory", scope: USER, id: "nope", revision: null } },
      coverage: "delete_active",
    });
    expect(r.items[0].state).toBe("no_change");
    expect(r.completion).toBe("complete");
  });

  test("other targets and coverages are unsupported", () => {
    expect(
      errorKind(() => call("forget", { context: context(), request_id: "f", target: { scope: USER }, coverage: "delete_active" })),
    ).toBe("unsupported");
    expect(
      errorKind(() =>
        call("forget", {
          context: context(),
          request_id: "f",
          target: { item: { service: "markdown-memory", scope: USER, id: "a", revision: null } },
          coverage: "delete_derived",
        }),
      ),
    ).toBe("unsupported");
  });
});

describe("lifecycle and revision", () => {
  test("active with mtime-ms revision, then forgotten after forget", () => {
    const ref = remember(WORKSPACE, "x", { key: "item" }).items[0].reference;
    const ids = ["item", "missing"];
    const res = call("lifecycle", { context: context(), ids });
    expect(res.items).toEqual([
      { id: "item", state: "active", revision: String(mtime(path.join(env.wsDir, "item.md"))), replacement_id: null },
      { id: "missing", state: "forgotten", revision: null, replacement_id: null },
    ]);
    call("forget", { context: context([WORKSPACE], null), request_id: "f", target: { item: ref }, coverage: "delete_active" });
    expect(call("lifecycle", { context: context(), ids: ["item"] }).items[0].state).toBe("forgotten");
  });

  test("revision grows after a manual edit", () => {
    const ref = remember(USER, "x", { key: "doc" }).items[0].reference;
    const file = path.join(env.userDir, "doc.md");
    const later = new Date(Number(ref.revision) + 5000);
    fs.writeFileSync(file, fs.readFileSync(file, "utf8") + "edited\n");
    fs.utimesSync(file, later, later);
    const res = call("lifecycle", { context: context(), ids: ["doc"] });
    expect(Number(res.items[0].revision)).toBeGreaterThan(Number(ref.revision));
    expect(res.items[0].revision).toBe(String(later.getTime()));
    expect(recall().items[0].reference.revision).toBe(String(later.getTime()));
  });

  test("a rewrite always yields a larger revision even within one millisecond", () => {
    let prev = Number(remember(USER, "x", { key: "doc" }).items[0].reference.revision);
    for (let i = 0; i < 20; i++) {
      const next = Number(remember(USER, `x${i}`, { key: "doc" }).items[0].reference.revision);
      expect(next).toBeGreaterThan(prev);
      prev = next;
    }
  });

  test("unreadable scope gives unknown, readable scopes give forgotten", () => {
    remember(USER, "x", { key: "present" });
    const target = path.join(env.ws, "elsewhere");
    fs.mkdirSync(target);
    fs.mkdirSync(path.join(env.ws, ".otto"));
    fs.symlinkSync(target, env.wsDir);
    const res = call("lifecycle", { context: context(), ids: ["gone", "present"] });
    expect(res.items[0]).toEqual({ id: "gone", state: "unknown", revision: null, replacement_id: null });
    expect(res.items[1].state).toBe("active");
    fs.unlinkSync(env.wsDir);
    fs.mkdirSync(env.wsDir);
    expect(call("lifecycle", { context: context(), ids: ["gone"] }).items[0].state).toBe("forgotten");
  });

  test("invalid ids are unknown", () => {
    expect(call("lifecycle", { context: context(), ids: ["Bad Id"] }).items[0].state).toBe("unknown");
  });
});

describe("lock", () => {
  test("lock timeout returns unavailable after waiting about 2 s and leaves the lock", () => {
    fs.mkdirSync(env.userDir, { recursive: true });
    const lock = path.join(env.userDir, LOCK_FILE);
    fs.writeFileSync(lock, "");
    const start = Date.now();
    expect(errorKind(() => remember(USER, "x", { key: "k" }))).toBe("unavailable");
    const waited = Date.now() - start;
    expect(waited).toBeGreaterThanOrEqual(1900);
    expect(waited).toBeLessThan(4000);
    expect(fs.existsSync(lock)).toBe(true);
    expect(fs.existsSync(path.join(env.userDir, "k.md"))).toBe(false);
  });

  test("a stale lock older than 30 s is removed and the write succeeds", () => {
    fs.mkdirSync(env.userDir, { recursive: true });
    const lock = path.join(env.userDir, LOCK_FILE);
    fs.writeFileSync(lock, "");
    const old = new Date(Date.now() - 31_000);
    fs.utimesSync(lock, old, old);
    expect(remember(USER, "x", { key: "k" }).items[0].state).toBe("applied");
    expect(fs.existsSync(lock)).toBe(false);
  });

  test("the lock is released after a failing write", () => {
    expect(errorKind(() => remember(USER, "x".repeat(40_000), { key: "k" }))).toBe("invalid_input");
    expect(fs.existsSync(path.join(env.userDir, LOCK_FILE))).toBe(false);
  });
});

describe("binary entry point", () => {
  test("main.ts speaks the stdin/stdout protocol and exits 0 with errors in the body", () => {
    const run = (input: string) => {
      const p = Bun.spawnSync(["bun", path.join(import.meta.dir, "../src/main.ts")], {
        cwd: env.ws,
        env: { ...process.env, HOME: env.home },
        stdin: new TextEncoder().encode(input),
      });
      return { code: p.exitCode, out: JSON.parse(p.stdout.toString()) };
    };
    const d = run('{"version":1,"operation":"describe"}');
    expect(d.code).toBe(0);
    expect(d.out.result.identity).toBe("markdown-memory");
    expect(run("not json")).toEqual({ code: 0, out: { error: { kind: "invalid_input" } } });
    expect(run('{"version":1,"operation":"observe","request":{}}').out).toEqual({ error: { kind: "unsupported" } });
    expect(run('{"version":1,"operation":"recall","request":{"context":{}}}').out).toEqual({ error: { kind: "invalid_input" } });
  });
});
