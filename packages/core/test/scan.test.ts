import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { scan } from "../src/scan.js";
import { SECRET, makeHome } from "./fixture.js";

describe("scan", async () => {
  const home = makeHome();
  const r = await scan({ home });
  const byId = (id: string) => r.sessions.find((s) => s.id === id)!;

  it("never opens a credential file", () => {
    const denied = r.filesOpened.filter((f) => /credential|auth\.json|\.key$|secret/i.test(f));
    expect(denied).toEqual([]);
    for (const f of r.filesOpened) expect(readFileSync(f, "utf8")).not.toContain(SECRET);
    expect(JSON.stringify(r)).not.toContain(SECRET);
  });

  it("opens nothing outside the history folders", () => {
    const allowed = [".claude/projects", ".claude/sessions", ".codex/sessions", ".codex/archived_sessions"];
    for (const f of r.filesOpened) {
      const rel = path.relative(home, f).split(path.sep).join("/");
      expect(allowed.some((a) => rel.startsWith(a + "/"))).toBe(true);
    }
  });

  it("reads a Claude Code session", () => {
    const s = byId("s-main");
    expect(s).toMatchObject({ tool: "claude-code", kind: "main", origin: "claude-vscode", toolVersion: "2.1.0", title: "Game menus" });
    expect(s.userMessages).toBe(2);
    expect(s.assistantMessages).toBe(2);
    expect(s.models).toEqual({ "claude-sonnet-5-5": 1, "claude-opus-5-5": 1 });
    expect(s.toolCalls).toEqual({ Read: 1, Edit: 2 });
    expect(s.startedAt).toBe("2026-10-01T10:00:00Z");
    expect(s.endedAt).toBe("2026-10-01T10:05:00Z");
    expect(s.warnings).toEqual(["1 unreadable lines skipped"]);
  });

  it("redacts keys, email addresses and the home folder in prompts", () => {
    const p = byId("s-main").prompts[0]!;
    expect(p).toContain("[key]");
    expect(p).toContain("[email]");
    expect(p).toContain("~");
    expect(p).not.toContain("sk-abcdef");
    expect(p).not.toContain(home);
    expect(byId("s-main").prompts[1]).toBe("Now fix the buttons");
  });

  it("marks Claude subagents and links them to the parent", () => {
    expect(byId("agent-1")).toMatchObject({ kind: "subagent", parentId: "s-main" });
  });

  it("reads a Codex desktop session and skips text the person did not type", () => {
    const s = byId("cx-main");
    expect(s).toMatchObject({ tool: "codex", kind: "main", origin: "codex_work_desktop", toolVersion: "0.160.0" });
    expect(s.prompts).toEqual(["Write a cover letter"]);
    expect(s.userMessages).toBe(1);
    expect(s.assistantMessages).toBe(1);
    expect(s.models).toEqual({ "gpt-5.6-sol": 1 });
    expect(s.toolCalls).toEqual({ apply_patch: 1 });
    expect(s.workspaceRoots).toEqual([path.join(home, "Documents", "Codex")]);
  });

  it("separates Codex reviewers from subagents", () => {
    expect(byId("cx-review")).toMatchObject({ kind: "reviewer", parentId: "cx-main" });
    expect(byId("cx-sub")).toMatchObject({ kind: "subagent", parentId: "cx-main" });
  });

  it("reports open Claude sessions and whether their process is alive", () => {
    const alive = r.live.find((l) => l.sessionId === "s-main")!;
    expect(alive).toMatchObject({ processAlive: true, status: "busy", origin: "claude-vscode", name: "game-menus" });
    expect(alive.updatedAt).toBe("2026-10-01T10:05:00.000Z");
    expect(r.live.find((l) => l.sessionId === "old")?.processAlive).toBe(false);
    expect(r.warnings.some((w) => w.includes("77.json"))).toBe(true);
  });

  it("works when a tool is not installed", async () => {
    const empty = await scan({ home: path.join(home, "nobody") });
    expect(empty).toMatchObject({ sessions: [], live: [], warnings: [] });
  });
});
