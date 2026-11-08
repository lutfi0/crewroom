import type { Session, ToolId } from "../model.js";
import { redact } from "../redact.js";

export const MAX_PROMPTS = 5;

export function emptySession(id: string, tool: ToolId, sourceFile: string): Session {
  return {
    id,
    tool,
    kind: "main",
    workspaceRoots: [],
    userMessages: 0,
    assistantMessages: 0,
    models: {},
    toolCalls: {},
    prompts: [],
    sourceFile,
    warnings: [],
  };
}

export function bump(map: Record<string, number>, key: string | undefined, by = 1): void {
  if (!key) return;
  map[key] = (map[key] ?? 0) + by;
}

export function trackTime(s: Session, ts: unknown): void {
  if (typeof ts !== "string" || !ts) return;
  if (!s.startedAt || ts < s.startedAt) s.startedAt = ts;
  if (!s.endedAt || ts > s.endedAt) s.endedAt = ts;
}

export function addPrompt(s: Session, text: string, home: string): void {
  s.userMessages += 1;
  if (s.prompts.length < MAX_PROMPTS) s.prompts.push(redact(text, { home }));
}

export function parseLine(line: string): Record<string, unknown> | undefined {
  if (!line.trim()) return undefined;
  try {
    const v: unknown = JSON.parse(line);
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : undefined;
  } catch {
    return undefined;
  }
}

export function obj(v: unknown): Record<string, unknown> {
  return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
}

export function str(v: unknown): string | undefined {
  return typeof v === "string" && v ? v : undefined;
}

/** Joins the text parts of a message content field that is either a string or a list of parts. */
export function textOf(content: unknown, partTypes: string[]): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .map((p) => obj(p))
    .filter((p) => partTypes.includes(String(p.type)))
    .map((p) => String(p.text ?? ""))
    .join(" ");
}
