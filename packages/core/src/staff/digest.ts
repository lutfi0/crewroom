import { basename } from "node:path";
import type { Session } from "../model.js";

/** A session as the staffing model sees it. `ref` is a short handle so ids never leave the machine. */
export interface DigestEntry {
  ref: string;
  session: Session;
  text: string;
}

export interface DigestOptions {
  /** Upper bound for the whole digest, in characters. Prompts are shortened first to fit. */
  maxChars?: number;
  /** Prompts per session. */
  maxPrompts?: number;
}

const SLUG = /^[a-z0-9]+(-[a-z0-9]+){2,}$/;

/** Sessions worth staffing: ones a person started and typed into. */
export function staffable(sessions: Session[]): Session[] {
  return sessions.filter((s) => s.kind === "main" && s.userMessages > 0);
}

/** The folder name, unless it is a generated slug (Codex Work names folders after the first prompt). */
function folderLabel(s: Session): string {
  const dir = s.workspaceRoots[0] ?? s.cwd;
  if (!dir) return "-";
  const name = basename(dir.replace(/[\\/]+$/, ""));
  return !name || SLUG.test(name) ? "-" : name;
}

function topTools(s: Session, n = 5): string {
  return (
    Object.entries(s.toolCalls)
      .sort((a, b) => b[1] - a[1])
      .slice(0, n)
      .map(([k, v]) => `${k}×${v}`)
      .join(", ") || "none"
  );
}

function render(ref: string, s: Session, promptLen: number, maxPrompts: number): string {
  const lines = [
    `### ${ref}`,
    `tool: ${s.tool} (${s.origin ?? "unknown"}) | folder: ${folderLabel(s)} | ${(s.startedAt ?? "?").slice(0, 10)} to ${(s.endedAt ?? "?").slice(0, 10)} | typed messages: ${s.userMessages}`,
  ];
  if (s.title) lines.push(`title: ${s.title}`);
  lines.push(`tools used: ${topTools(s)}`);
  for (const p of s.prompts.slice(0, maxPrompts)) {
    lines.push(`- ${p.length > promptLen ? p.slice(0, promptLen) + "…" : p}`);
  }
  return lines.join("\n");
}

/**
 * Turns sessions into the text block the staffing model reads.
 * Only what the readers already keep goes in: titles, redacted prompt excerpts, folder names
 * (never full paths), tool counts and dates.
 */
export function buildDigest(sessions: Session[], opts: DigestOptions = {}): DigestEntry[] {
  const maxChars = opts.maxChars ?? 60_000;
  const maxPrompts = opts.maxPrompts ?? 3;
  const list = staffable(sessions);
  let promptLen = 300;
  for (;;) {
    const entries = list.map((s, i) => {
      const ref = `s${i + 1}`;
      return { ref, session: s, text: render(ref, s, promptLen, maxPrompts) };
    });
    const total = entries.reduce((n, e) => n + e.text.length + 2, 0);
    if (total <= maxChars || promptLen <= 40) return entries;
    promptLen = Math.floor(promptLen * 0.7);
  }
}

export function digestText(entries: DigestEntry[]): string {
  return entries.map((e) => e.text).join("\n\n");
}
