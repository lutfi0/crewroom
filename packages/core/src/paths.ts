import os from "node:os";
import path from "node:path";

/** The only folders Crewroom reads. Tool config folders and credential files sit outside them. */
export interface ToolPaths {
  home: string;
  claudeProjects: string;
  claudeLiveSessions: string;
  codexSessions: string;
  codexArchived: string;
}

export function toolPaths(home: string = os.homedir()): ToolPaths {
  return {
    home,
    claudeProjects: path.join(home, ".claude", "projects"),
    claudeLiveSessions: path.join(home, ".claude", "sessions"),
    codexSessions: path.join(home, ".codex", "sessions"),
    codexArchived: path.join(home, ".codex", "archived_sessions"),
  };
}

export function readRoots(p: ToolPaths): string[] {
  return [p.claudeProjects, p.claudeLiveSessions, p.codexSessions, p.codexArchived];
}
