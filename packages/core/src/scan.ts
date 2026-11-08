import type { ScanResult } from "./model.js";
import { readRoots, toolPaths } from "./paths.js";
import { readClaudeCode } from "./readers/claude-code.js";
import { readClaudeLive } from "./readers/claude-live.js";
import { readCodex } from "./readers/codex.js";
import { SafeFs } from "./safe-fs.js";

export interface ScanOptions {
  /** Home folder to read from. Defaults to the current user's. Tests point it at a fixture. */
  home?: string;
}

/** Reads every supported tool's local history. Read-only; opens nothing outside the tool history folders. */
export async function scan(opts: ScanOptions = {}): Promise<ScanResult> {
  const paths = toolPaths(opts.home);
  const fs = new SafeFs(readRoots(paths));
  const warnings: string[] = [];

  const [claude, codex, live] = await Promise.all([
    readClaudeCode(fs, paths.claudeProjects, paths.home),
    readCodex(fs, [paths.codexSessions, paths.codexArchived], paths.home),
    readClaudeLive(fs, paths.claudeLiveSessions),
  ]);
  warnings.push(...live.warnings);

  const sessions = [...claude, ...codex].sort((a, b) => (a.startedAt ?? "").localeCompare(b.startedAt ?? ""));
  return { sessions, live: live.live, warnings, filesOpened: [...fs.opened] };
}
