/** Tools Crewroom can read today. */
export type ToolId = "claude-code" | "codex";

/**
 * main: a session a person started and talks to.
 * subagent: a helper session spawned by another session.
 * reviewer: an automatic approval check (for example Codex's request reviewer); never shown as crew.
 */
export type SessionKind = "main" | "subagent" | "reviewer";

/** One conversation with one tool, normalised across tools. */
export interface Session {
  id: string;
  tool: ToolId;
  kind: SessionKind;
  parentId?: string;
  /** Where it was started, as the tool reports it (claude-vscode, claude-desktop, cli, codex_work_desktop, ...). */
  origin?: string;
  cwd?: string;
  workspaceRoots: string[];
  title?: string;
  startedAt?: string;
  endedAt?: string;
  /** Messages a person actually typed. System and tool messages are not counted. */
  userMessages: number;
  assistantMessages: number;
  /** Model name to number of assistant turns. */
  models: Record<string, number>;
  /** Tool name to number of calls. */
  toolCalls: Record<string, number>;
  /** First few prompts, redacted and shortened. */
  prompts: string[];
  sourceFile: string;
  toolVersion?: string;
  warnings: string[];
}

/** A session that a running tool process says is open right now. */
export interface LiveSession {
  tool: ToolId;
  sessionId: string;
  pid: number;
  processAlive: boolean;
  status?: string;
  origin?: string;
  name?: string;
  cwd?: string;
  updatedAt?: string;
  toolVersion?: string;
}

export interface ScanResult {
  sessions: Session[];
  live: LiveSession[];
  warnings: string[];
  /** Every file the scan opened. Lets people check what Crewroom read. */
  filesOpened: string[];
}
