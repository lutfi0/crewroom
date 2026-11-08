#!/usr/bin/env node
import { copyFile } from "node:fs/promises";
import type { ScanResult, Session } from "./model.js";
import { scan } from "./scan.js";
import { type Crew, emptyCrew } from "./staff/crew.js";
import { ClaudeCliRunner, defaultWorkDir } from "./staff/runner.js";
import { pendingEntries, staff, systemPrompt, userPrompt } from "./staff/staffing.js";
import { crewFile, dataDir, loadCrew, saveCrew } from "./store.js";

const HELP = `Usage: crewroom <command> [options]

Commands:
  scan    Read local AI tool history and print what was found. Nothing is written or sent.
            --json   Print the full result as JSON
            --all    Also list subagent and reviewer sessions
            --files  List every file that was opened
  staff   Place sessions the crew has not seen yet into crew members, using your own
          Claude Code (claude -p) and your own plan. Saves the crew to ~/.crewroom/crew.json.
            --dry-run        Print exactly what would be sent, send nothing
            --no-save        Show the result without saving it
            --reset          Start a new crew (the old file is kept as crew.prev.json)
            --lang <name>    Language for names and roles (default: English)
            --model <name>   Claude model alias (default: sonnet)
  crew    Print the saved crew.
`;

function count<T>(items: T[], key: (t: T) => string): string {
  const m = new Map<string, number>();
  for (const i of items) m.set(key(i), (m.get(key(i)) ?? 0) + 1);
  return [...m].sort((a, b) => b[1] - a[1]).map(([k, v]) => `${k} ${v}`).join(", ") || "none";
}

function row(s: Session): string {
  const date = (s.startedAt ?? "").slice(0, 10).padEnd(10);
  const tool = s.tool.padEnd(11);
  const origin = (s.origin ?? "?").slice(0, 20).padEnd(20);
  const msgs = String(s.userMessages).padStart(4);
  const label = (s.title ?? s.prompts[0] ?? "").slice(0, 70);
  return `${date}  ${tool} ${origin} ${msgs}  ${label}`;
}

function printScan(r: ScanResult, all: boolean, files: boolean): void {
  const main = r.sessions.filter((s) => s.kind === "main" && s.userMessages > 0);
  const dates = r.sessions.map((s) => s.startedAt).filter((d): d is string => !!d).sort();
  console.log(`Sessions: ${r.sessions.length} (${count(r.sessions, (s) => s.kind)})`);
  console.log(`Crew-relevant sessions: ${main.length}, typed messages: ${main.reduce((n, s) => n + s.userMessages, 0)}`);
  console.log(`By tool: ${count(main, (s) => s.tool)}`);
  console.log(`By origin: ${count(main, (s) => s.origin ?? "unknown")}`);
  if (dates.length) console.log(`History on disk: ${dates[0]?.slice(0, 10)} to ${dates.at(-1)?.slice(0, 10)}`);
  console.log("");
  console.log("Date        Tool        Origin               Msgs  Title or first prompt");
  for (const s of all ? r.sessions : main) console.log(row(s) + (all && s.kind !== "main" ? `  [${s.kind}]` : ""));
  console.log("");
  const alive = r.live.filter((l) => l.processAlive);
  console.log(`Open right now: ${alive.length}`);
  for (const l of alive) console.log(`  ${(l.status ?? "?").padEnd(6)} ${(l.origin ?? "?").padEnd(16)} ${l.name ?? l.sessionId}`);
  if (r.warnings.length) console.log(`\nWarnings:\n  ${r.warnings.join("\n  ")}`);
  console.log(`\nFiles opened: ${r.filesOpened.length}${files ? "\n  " + r.filesOpened.join("\n  ") : " (use --files to list them)"}`);
}

function printCrew(crew: Crew, highlight: string[] = []): void {
  if (!crew.members.length) {
    console.log("No crew yet. Run: crewroom staff");
    return;
  }
  for (const m of crew.members) {
    const tools = count(m.sessions, (s) => s.tool);
    const msgs = m.sessions.reduce((n, s) => n + s.userMessages, 0);
    const mark = highlight.includes(m.id) ? "  [new]" : "";
    console.log(`${m.name}, ${m.role}${mark}`);
    console.log(`  ${m.summary}`);
    console.log(`  ${m.sessions.length} sessions, ${msgs} typed messages (${tools}), confidence ${m.confidence}`);
    console.log(`  Why: ${m.reason}`);
    for (const s of m.sessions) console.log(`    ${(s.startedAt ?? "").slice(0, 10)}  ${(s.label ?? s.title ?? "(untitled)").slice(0, 70)}`);
    console.log("");
  }
  if (crew.unplaced.length) {
    console.log(`Not placed: ${crew.unplaced.length}`);
    for (const u of crew.unplaced) console.log(`  ${(u.session.label ?? u.session.title ?? "(untitled)").slice(0, 50).padEnd(50)}  ${u.reason}`);
  }
}

function option(argv: string[], name: string): string | undefined {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : undefined;
}

async function runStaff(argv: string[]): Promise<void> {
  const flags = new Set(argv);
  const dir = dataDir();
  const language = option(argv, "--lang") ?? "English";
  const reset = flags.has("--reset");
  const crew = reset ? emptyCrew() : await loadCrew(dir);
  const { sessions } = await scan();
  const entries = pendingEntries(crew, sessions);

  if (flags.has("--dry-run")) {
    const prompt = userPrompt(crew, entries);
    console.log("=== System prompt ===\n" + systemPrompt(language));
    console.log("\n=== Message ===\n" + prompt);
    console.log(`\n${entries.length} sessions, ${prompt.length} characters. Nothing was sent.`);
    return;
  }
  if (!entries.length) {
    console.log("Every session is already placed. Nothing to do.");
    return;
  }

  console.log(`Placing ${entries.length} sessions with your Claude Code. This usually takes under a minute...`);
  const runner = new ClaudeCliRunner({ model: option(argv, "--model"), workDir: defaultWorkDir(dir) });
  const result = await staff(crew, sessions, { runner, language });
  console.log("");
  printCrew(result.crew, result.newMembers);
  if (result.warnings.length) console.log(`\nWarnings:\n  ${result.warnings.join("\n  ")}`);

  if (flags.has("--no-save")) {
    console.log("\nNot saved (--no-save).");
    return;
  }
  if (reset) await copyFile(crewFile(dir), crewFile(dir).replace(/\.json$/, ".prev.json")).catch(() => undefined);
  await saveCrew(dir, result.crew);
  console.log(`\nSaved to ${crewFile(dir)}: ${result.newMembers.length} new members, ${result.assigned} sessions placed, ${result.unplaced} not placed.`);
}

async function main(): Promise<void> {
  const [command = "help", ...argv] = process.argv.slice(2);
  const flags = new Set(argv);
  switch (command) {
    case "scan": {
      const result = await scan();
      if (flags.has("--json")) console.log(JSON.stringify(result, null, 2));
      else printScan(result, flags.has("--all"), flags.has("--files"));
      return;
    }
    case "staff":
      return runStaff(argv);
    case "crew":
      return printCrew(await loadCrew(dataDir()));
    default:
      console.log(HELP);
  }
}

main().catch((e: unknown) => {
  console.error(e instanceof Error ? e.message : e);
  process.exit(1);
});
