import { spawn } from "node:child_process";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

/** Something that answers one prompt with JSON matching a schema. */
export interface LlmRunner {
  readonly name: string;
  runJson(req: { system: string; prompt: string; schema: object }): Promise<unknown>;
}

export class RunnerError extends Error {}

export interface ClaudeCliOptions {
  /** Executable name or path. Defaults to `claude` on PATH. */
  command?: string;
  model?: string;
  /** Empty folder the CLI runs in, so no project instructions are picked up. */
  workDir: string;
  timeoutMs?: number;
}

/**
 * Runs the person's own installed Claude Code (`claude -p`), so the call uses their own sign-in
 * and plan. Crewroom never sees or stores credentials. The CLI runs with no tools, no MCP servers,
 * no saved session, and in restricted mode (user and project settings files ignored).
 */
export class ClaudeCliRunner implements LlmRunner {
  readonly name = "claude-code";
  constructor(private readonly opts: ClaudeCliOptions) {}

  args(system: string, schema: object): string[] {
    return [
      "-p",
      "--model", this.opts.model ?? "sonnet",
      "--no-session-persistence",
      "--restricted",
      "--tools", "",
      "--strict-mcp-config",
      "--output-format", "json",
      "--json-schema", JSON.stringify(schema),
      "--system-prompt", system,
    ];
  }

  runJson(req: { system: string; prompt: string; schema: object }): Promise<unknown> {
    mkdirSync(this.opts.workDir, { recursive: true });
    const timeoutMs = this.opts.timeoutMs ?? 10 * 60_000;
    return new Promise((resolve, reject) => {
      const child = spawn(this.opts.command ?? "claude", this.args(req.system, req.schema), {
        cwd: this.opts.workDir,
        stdio: ["pipe", "pipe", "pipe"],
        windowsHide: true,
      });
      let out = "";
      let err = "";
      const timer = setTimeout(() => {
        child.kill();
        reject(new RunnerError(`claude did not answer within ${Math.round(timeoutMs / 1000)} s`));
      }, timeoutMs);
      child.stdout.on("data", (d: Buffer) => (out += d.toString("utf8")));
      child.stderr.on("data", (d: Buffer) => (err += d.toString("utf8")));
      child.on("error", (e: NodeJS.ErrnoException) => {
        clearTimeout(timer);
        reject(
          new RunnerError(
            e.code === "ENOENT"
              ? "Claude Code (claude) was not found on PATH. Install it and sign in once, then try again."
              : e.message,
          ),
        );
      });
      child.on("close", (code) => {
        clearTimeout(timer);
        try {
          resolve(parseCliResult(out));
        } catch (e) {
          const detail = (err.trim() || out.trim()).slice(0, 400);
          reject(new RunnerError(`claude exited with code ${code}: ${e instanceof Error ? e.message : e}${detail ? `\n${detail}` : ""}`));
        }
      });
      child.stdin.end(req.prompt, "utf8");
    });
  }
}

/** Pulls the structured answer out of `claude -p --output-format json`. */
export function parseCliResult(stdout: string): unknown {
  let v: Record<string, unknown>;
  try {
    v = JSON.parse(stdout) as Record<string, unknown>;
  } catch {
    throw new RunnerError("the output was not JSON");
  }
  if (v.is_error) throw new RunnerError(String(v.result ?? v.subtype ?? "claude reported an error"));
  if (v.structured_output !== undefined) return v.structured_output;
  if (typeof v.result === "string") {
    try {
      return JSON.parse(v.result);
    } catch {
      /* fall through */
    }
  }
  throw new RunnerError("no structured answer in the output");
}

export function defaultWorkDir(dataDir: string): string {
  return join(dataDir, "llm-workdir");
}
