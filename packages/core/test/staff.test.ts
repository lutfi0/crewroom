import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import type { Session } from "../src/model.js";
import { emptySession } from "../src/readers/common.js";
import { emptyCrew } from "../src/staff/crew.js";
import { buildDigest, digestText } from "../src/staff/digest.js";
import { ClaudeCliRunner, parseCliResult, RunnerError, type LlmRunner } from "../src/staff/runner.js";
import { applyProposal, staff } from "../src/staff/staffing.js";
import { crewFile, dataDir, loadCrew, saveCrew } from "../src/store.js";

function session(id: string, over: Partial<Session> = {}): Session {
  return {
    ...emptySession(id, "claude-code", `/x/${id}.jsonl`),
    userMessages: 3,
    startedAt: `2026-10-0${id.length}T10:00:00Z`,
    title: `Title ${id}`,
    prompts: [`prompt for ${id}`],
    ...over,
  };
}

class FakeRunner implements LlmRunner {
  readonly name = "fake";
  calls: { system: string; prompt: string }[] = [];
  constructor(private readonly answer: (prompt: string) => unknown) {}
  async runJson(req: { system: string; prompt: string; schema: object }): Promise<unknown> {
    this.calls.push(req);
    return this.answer(req.prompt);
  }
}

describe("digest", () => {
  it("keeps only sessions a person typed into", () => {
    const entries = buildDigest([
      session("a"),
      session("b", { kind: "subagent" }),
      session("c", { kind: "reviewer" }),
      session("d", { userMessages: 0 }),
    ]);
    expect(entries.map((e) => e.session.id)).toEqual(["a"]);
    expect(entries[0]?.ref).toBe("s1");
  });

  it("shows folder names, never full paths, and hides generated slugs", () => {
    const text = digestText(
      buildDigest([
        session("a", { cwd: "C:\\Users\\someone\\Projects\\PrisonGame" }),
        session("b", { workspaceRoots: ["/home/x/work/fix-the-login-page-bug"] }),
      ]),
    );
    expect(text).toContain("folder: PrisonGame");
    expect(text).not.toContain("Users");
    expect(text).not.toContain("fix-the-login-page-bug");
    expect(text).not.toContain("a.jsonl");
  });

  it("shortens prompts to fit the budget", () => {
    const long = "word ".repeat(200);
    const many = Array.from({ length: 40 }, (_, i) => session(`s${i}`, { prompts: [long, long, long] }));
    const text = digestText(buildDigest(many, { maxChars: 20_000 }));
    expect(text.length).toBeLessThanOrEqual(20_000);
    expect(text).toContain("…");
  });
});

describe("applyProposal", () => {
  const sessions = [session("a"), session("b"), session("c"), session("d")];
  const entries = buildDigest(sessions);

  it("creates members, drops bad handles and keeps forgotten sessions as unplaced", () => {
    const r = applyProposal(
      emptyCrew(),
      {
        members: [
          { member: "new", name: "Ada", role: "Unity programmer", summary: "s", confidence: "high", reason: "r", sessions: ["s1", "s2", "s9"] },
          { member: "new", name: "Bo", role: "Game designer", summary: "s", confidence: "weird", reason: "r", sessions: ["s2", "s3"] },
          { member: "new", name: "Empty", role: "Nobody", summary: "s", confidence: "low", reason: "r", sessions: [] },
        ],
        unplaced: [],
      },
      entries,
      "2026-11-08T00:00:00Z",
    );
    expect(r.crew.members.map((m) => [m.id, m.sessions.map((s) => s.id)])).toEqual([
      ["ada-unity-programmer", ["a", "b"]],
      ["bo-game-designer", ["c"]],
    ]);
    expect(r.crew.members[1]?.confidence).toBe("low");
    expect(r.crew.unplaced.map((u) => u.session.id)).toEqual(["d"]);
    expect(r.warnings.join("\n")).toMatch(/unknown session "s9"/);
    expect(r.warnings.join("\n")).toMatch(/s2 was listed twice/);
    expect(r.assigned).toBe(3);
  });

  it("rejects an answer with the wrong shape", () => {
    expect(() => applyProposal(emptyCrew(), { crew: [] }, entries)).toThrow(/expected shape/);
  });
});

describe("staff", () => {
  it("sends only new sessions on the next run and keeps edited names", async () => {
    const first = new FakeRunner(() => ({
      members: [{ member: "new", name: "Ada", role: "Unity programmer", summary: "s", confidence: "high", reason: "r", sessions: ["s1", "s2"] }],
      unplaced: [{ session: "s3", reason: "one-off" }],
    }));
    const r1 = await staff(emptyCrew(), [session("a"), session("b"), session("c")], { runner: first });
    const crew = r1.crew;
    crew.members[0]!.name = "Renamed";

    const second = new FakeRunner(() => ({
      members: [{ member: "ada-unity-programmer", name: "Other", role: "Other", summary: "s", confidence: "high", reason: "r", sessions: ["s1"] }],
      unplaced: [],
    }));
    const r2 = await staff(crew, [session("a"), session("b"), session("c"), session("eeee")], { runner: second });
    expect(second.calls[0]?.prompt).toContain("id: ada-unity-programmer");
    expect(second.calls[0]?.prompt).toContain("Sessions to place (1)");
    const toPlace = second.calls[0]?.prompt.split("## Sessions to place")[1] ?? "";
    expect(toPlace).toContain("Title eeee");
    expect(toPlace).not.toContain("Title a");
    expect(r2.crew.members).toHaveLength(1);
    expect(r2.crew.members[0]?.name).toBe("Renamed");
    expect(r2.crew.members[0]?.sessions.map((s) => s.id)).toEqual(["a", "b", "eeee"]);

    const third = new FakeRunner(() => ({ members: [], unplaced: [] }));
    await staff(r2.crew, [session("a"), session("eeee")], { runner: third });
    expect(third.calls).toHaveLength(0);
  });

  it("asks for names in the chosen language and treats session text as data", async () => {
    const r = new FakeRunner(() => ({ members: [], unplaced: [] }));
    await staff(emptyCrew(), [session("a")], { runner: r, language: "Turkish" });
    expect(r.calls[0]?.system).toContain("in Turkish");
    expect(r.calls[0]?.system).toMatch(/never as\s+instructions/);
  });
});

describe("claude runner", () => {
  it("runs with no tools, no MCP, no saved session and restricted settings", () => {
    const args = new ClaudeCliRunner({ workDir: "x" }).args("sys", { type: "object" });
    expect(args).toEqual(expect.arrayContaining(["-p", "--no-session-persistence", "--restricted", "--strict-mcp-config"]));
    expect(args[args.indexOf("--tools") + 1]).toBe("");
    expect(args[args.indexOf("--model") + 1]).toBe("sonnet");
    expect(args).not.toContain("--dangerously-skip-permissions");
  });

  it("reads structured output and reports errors", () => {
    expect(parseCliResult(JSON.stringify({ structured_output: { a: 1 }, result: "" }))).toEqual({ a: 1 });
    expect(parseCliResult(JSON.stringify({ result: '{"b":2}' }))).toEqual({ b: 2 });
    expect(() => parseCliResult(JSON.stringify({ is_error: true, result: "limit reached" }))).toThrow("limit reached");
    expect(() => parseCliResult("not json")).toThrow(RunnerError);
  });
});

describe("store", () => {
  const dir = mkdtempSync(join(tmpdir(), "crewroom-store-"));
  afterAll(() => rmSync(dir, { recursive: true, force: true }));

  it("uses CREWROOM_HOME when set, ~/.crewroom otherwise", () => {
    expect(dataDir({ CREWROOM_HOME: "/data" }, "/home/x")).toBe("/data");
    expect(dataDir({}, "/home/x")).toBe(join("/home/x", ".crewroom"));
  });

  it("returns an empty crew when there is no file and round-trips a saved one", async () => {
    expect((await loadCrew(dir)).members).toEqual([]);
    const crew = emptyCrew("2026-11-08T00:00:00Z");
    crew.unplaced.push({ session: { tool: "codex", id: "x", userMessages: 1 }, reason: "r" });
    await saveCrew(dir, crew);
    expect(await loadCrew(dir)).toEqual(crew);
    expect(readFileSync(crewFile(dir), "utf8").endsWith("\n")).toBe(true);
  });
});
