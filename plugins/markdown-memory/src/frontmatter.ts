// Hand-written parser and serializer for the three-key frontmatter
// (name, description, type). Values are plain or double-quoted scalars.

export const TYPES = ["user", "feedback", "project", "reference"] as const;
export type MemoryType = (typeof TYPES)[number];
export const MAX_DESCRIPTION_CHARS = 150;

export interface ParsedMemory {
  description: string;
  type: MemoryType;
  body: string;
  /** True when a well-formed frontmatter block was found. */
  hasFrontmatter: boolean;
}

export function isType(v: string): v is MemoryType {
  return (TYPES as readonly string[]).includes(v);
}

/** One line, no control characters, at most 150 code points. */
export function normalizeDescription(raw: string): string {
  const oneLine = raw.replace(/[\p{Cc}\s]+/gu, " ").trim();
  return Array.from(oneLine).slice(0, MAX_DESCRIPTION_CHARS).join("").trim();
}

export function firstLine(text: string): string {
  for (const line of text.split(/\r?\n/)) {
    const t = line.trim().replace(/^#+\s*/, "").trim();
    if (t) return t;
  }
  return "";
}

function scalar(raw: string): string | null {
  const v = raw.trim();
  if (v.startsWith('"')) {
    if (v.length < 2 || !v.endsWith('"')) return null;
    try {
      const parsed = JSON.parse(v);
      return typeof parsed === "string" ? parsed : null;
    } catch {
      return null;
    }
  }
  return v;
}

export function parseMemory(text: string): ParsedMemory {
  const normalized = text.replace(/\r\n/g, "\n");
  const fallback = (): ParsedMemory => ({
    description: normalizeDescription(firstLine(normalized)),
    type: "project",
    body: normalized,
    hasFrontmatter: false,
  });
  if (!normalized.startsWith("---\n")) return fallback();
  const lines = normalized.slice(4).split("\n");
  const end = lines.indexOf("---");
  if (end < 0) return fallback();
  const values: Record<string, string> = {};
  for (const line of lines.slice(0, end)) {
    if (line.trim() === "") continue;
    const m = /^([a-z]+):(.*)$/.exec(line);
    if (!m) return fallback();
    const v = scalar(m[2]);
    if (v === null) return fallback();
    values[m[1]] = v;
  }
  const body = lines.slice(end + 1).join("\n").replace(/^\n+/, "");
  const description = normalizeDescription(values.description ?? "") || normalizeDescription(firstLine(body));
  const type = values.type !== undefined && isType(values.type) ? values.type : "project";
  return { description, type, body, hasFrontmatter: true };
}

function yamlScalar(v: string): string {
  return /^[\p{L}\p{N}][^:#"'\n]*$/u.test(v) && v === v.trim() ? v : JSON.stringify(v);
}

export function serializeMemory(name: string, description: string, type: MemoryType, body: string): string {
  const b = body.endsWith("\n") ? body : body + "\n";
  return `---\nname: ${name}\ndescription: ${yamlScalar(description)}\ntype: ${type}\n---\n\n${b}`;
}
