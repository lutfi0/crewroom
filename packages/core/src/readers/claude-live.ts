import type { LiveSession } from "../model.js";
import type { SafeFs } from "../safe-fs.js";
import { obj, str } from "./common.js";

/**
 * Reads the per-process files Claude Code keeps in ~/.claude/sessions while a session is open.
 * These files are not a documented interface, so every field is optional and unknown shapes are skipped.
 * The .key files beside them are never opened.
 */
export async function readClaudeLive(fs: SafeFs, dir: string): Promise<{ live: LiveSession[]; warnings: string[] }> {
  const files = await fs.listFiles(dir, { match: (n) => /^\d+\.json$/.test(n) });
  const live: LiveSession[] = [];
  const warnings: string[] = [];
  for (const file of files) {
    let j: Record<string, unknown>;
    try {
      j = obj(JSON.parse(await fs.readText(file)));
    } catch {
      warnings.push(`Unreadable live session file skipped: ${file}`);
      continue;
    }
    const pid = Number(j.pid);
    const sessionId = str(j.sessionId);
    if (!sessionId || !Number.isInteger(pid)) continue;
    const updated = Number(j.updatedAt);
    live.push({
      tool: "claude-code",
      sessionId,
      pid,
      processAlive: isAlive(pid),
      status: str(j.status),
      origin: str(j.entrypoint),
      name: str(j.name),
      cwd: str(j.cwd),
      updatedAt: Number.isFinite(updated) && updated > 0 ? new Date(updated).toISOString() : undefined,
      toolVersion: str(j.version),
    });
  }
  return { live, warnings };
}

export function isAlive(pid: number): boolean {
  if (!(pid > 0)) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return (e as NodeJS.ErrnoException).code === "EPERM";
  }
}
