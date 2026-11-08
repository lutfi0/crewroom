import path from "node:path";
import type { Session } from "../model.js";
import type { SafeFs } from "../safe-fs.js";
import { addPrompt, bump, emptySession, obj, parseLine, str, textOf, trackTime } from "./common.js";

/** Codex starts automatic approval checks with this sentence. They are not crew. */
const REVIEWER_PROMPT = "The following is the Codex agent history whose request action you are assessing";

/** Text Codex adds to a user turn that the person did not type. */
const NOT_TYPED = /^(<|# AGENTS\.md instructions)/;

const RECORD_TYPES = /"type":"(session_meta|turn_context|response_item)"/;
const ITEM_TYPES = /"payload":\{"type":"(message|function_call|custom_tool_call|local_shell_call)"/;
const OTHER_ITEM = /"payload":\{"type":"/;

/**
 * Reads Codex rollouts from ~/.codex/sessions and ~/.codex/archived_sessions.
 * The CLI, the VS Code extension and the ChatGPT desktop app's Codex mode all write here;
 * the originator field tells them apart. Rollouts can be gigabytes, so lines whose type is not
 * needed are skipped before JSON parsing.
 */
export async function readCodex(fs: SafeFs, dirs: string[], home: string): Promise<Session[]> {
  const sessions: Session[] = [];
  for (const dir of dirs) {
    const files = await fs.listFiles(dir, { recursive: true, match: (n) => n.startsWith("rollout-") && n.endsWith(".jsonl") });
    for (const file of files) sessions.push(await readOne(fs, file, home));
  }
  return sessions;
}

/**
 * When a person attaches files, Codex wraps the message as "# Files mentioned by the user: ...
 * ## My request: <what they typed>". Keep only what they typed.
 */
export function typedPart(text: string): string {
  if (!text.startsWith("# Files mentioned by the user")) return text;
  const m = /^##\s*My request[^:\n]*:\s*/m.exec(text);
  return m ? text.slice(m.index + m[0].length).trim() : text;
}

function wanted(line: string): boolean {
  const head = line.slice(0, 240);
  if (!RECORD_TYPES.test(head)) return false;
  if (!head.includes('"type":"response_item"')) return true;
  // Unknown key order: parse rather than risk dropping a needed record.
  return ITEM_TYPES.test(head) || !OTHER_ITEM.test(head);
}

async function readOne(fs: SafeFs, file: string, home: string): Promise<Session> {
  const s = emptySession(path.basename(file, ".jsonl").replace(/^rollout-/, ""), "codex", file);
  let firstTyped: string | undefined;
  let isSub = false;
  let badLines = 0;

  for await (const line of fs.lines(file)) {
    if (!wanted(line)) continue;
    const j = parseLine(line);
    if (!j) {
      if (line.trim()) badLines += 1;
      continue;
    }
    trackTime(s, j.timestamp);
    const p = obj(j.payload);

    if (j.type === "session_meta") {
      s.id = str(p.id) ?? str(p.session_id) ?? s.id;
      s.cwd = str(p.cwd) ?? s.cwd;
      s.origin = str(p.originator) ?? s.origin;
      s.toolVersion = str(p.cli_version) ?? s.toolVersion;
      const roots = p.runtime_workspace_roots;
      if (Array.isArray(roots)) s.workspaceRoots = roots.filter((r): r is string => typeof r === "string" && r !== "");
      const parent = str(p.parent_thread_id);
      if (parent) s.parentId = parent;
      if (parent || (p.source && typeof p.source === "object")) isSub = true;
    } else if (j.type === "turn_context") {
      bump(s.models, str(p.model));
    } else if (j.type === "response_item") {
      if (p.type === "message" && p.role === "user") {
        const text = typedPart(textOf(p.content, ["input_text", "text"]).trim());
        if (!text || NOT_TYPED.test(text)) continue;
        if (firstTyped === undefined) firstTyped = text;
        addPrompt(s, text, home);
      } else if (p.type === "message" && p.role === "assistant") {
        s.assistantMessages += 1;
      } else if (p.type === "function_call" || p.type === "custom_tool_call" || p.type === "local_shell_call") {
        bump(s.toolCalls, str(p.name) ?? String(p.type));
      }
    }
  }

  if (firstTyped?.startsWith(REVIEWER_PROMPT)) s.kind = "reviewer";
  else if (isSub) s.kind = "subagent";
  if (s.workspaceRoots.length === 0 && s.cwd) s.workspaceRoots = [s.cwd];
  if (badLines) s.warnings.push(`${badLines} unreadable lines skipped`);
  return s;
}
