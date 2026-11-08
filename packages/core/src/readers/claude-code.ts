import path from "node:path";
import type { Session } from "../model.js";
import type { SafeFs } from "../safe-fs.js";
import { addPrompt, bump, emptySession, obj, parseLine, str, textOf, trackTime } from "./common.js";

/** Text a person did not type: command wrappers, reminders, interrupt markers. */
const NOT_TYPED = /^(<|\[Request interrupted|Caveat:)/;

/**
 * Reads Claude Code transcripts from ~/.claude/projects. The terminal, the VS Code extension
 * and the desktop app's Code tab all write here; the entrypoint field tells them apart.
 */
export async function readClaudeCode(fs: SafeFs, projectsDir: string, home: string): Promise<Session[]> {
  const files = await fs.listFiles(projectsDir, { recursive: true, match: (n) => n.endsWith(".jsonl") });
  const sessions: Session[] = [];
  for (const file of files) sessions.push(await readOne(fs, file, home));
  return sessions;
}

async function readOne(fs: SafeFs, file: string, home: string): Promise<Session> {
  const parts = file.split(path.sep);
  const subIdx = parts.lastIndexOf("subagents");
  const s = emptySession(path.basename(file, ".jsonl"), "claude-code", file);
  if (subIdx > 0) {
    s.kind = "subagent";
    s.parentId = parts[subIdx - 1];
  }
  const assistantIds = new Set<string>();
  let customTitle: string | undefined;
  let aiTitle: string | undefined;
  let summary: string | undefined;
  let badLines = 0;

  for await (const line of fs.lines(file)) {
    const j = parseLine(line);
    if (!j) {
      if (line.trim()) badLines += 1;
      continue;
    }
    trackTime(s, j.timestamp);
    s.cwd ??= str(j.cwd);
    s.origin ??= str(j.entrypoint);
    s.toolVersion ??= str(j.version);
    if (j.isSidechain === true && s.kind === "main") s.kind = "subagent";

    const type = j.type;
    if (type === "custom-title") customTitle = str(j.customTitle) ?? str(j.title) ?? customTitle;
    else if (type === "ai-title") aiTitle = str(j.aiTitle) ?? str(j.title) ?? aiTitle;
    else if (type === "summary") summary ??= str(j.summary);

    const msg = obj(j.message);
    if (type === "user" && j.isMeta !== true) {
      const text = textOf(msg.content, ["text"]).trim();
      if (text && !NOT_TYPED.test(text)) addPrompt(s, text, home);
    } else if (type === "assistant") {
      const id = str(msg.id) ?? str(j.uuid) ?? String(assistantIds.size);
      if (!assistantIds.has(id)) {
        assistantIds.add(id);
        const model = str(msg.model);
        if (model && model !== "<synthetic>") bump(s.models, model);
      }
      if (Array.isArray(msg.content)) {
        for (const part of msg.content) {
          const p = obj(part);
          if (p.type === "tool_use") bump(s.toolCalls, str(p.name));
        }
      }
    }
  }
  s.assistantMessages = assistantIds.size;
  s.title = customTitle ?? aiTitle ?? summary;
  if (s.workspaceRoots.length === 0 && s.cwd) s.workspaceRoots = [s.cwd];
  if (badLines) s.warnings.push(`${badLines} unreadable lines skipped`);
  return s;
}
