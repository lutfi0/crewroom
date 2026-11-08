#!/usr/bin/env node
import type { ScanResult, Session } from "./model.js";
import { scan } from "./scan.js";

const HELP = `Usage: crewroom-scan [--json] [--all] [--files]

Reads local AI tool history and prints what Crewroom found. Nothing is written or sent anywhere.

  --json   Print the full result as JSON
  --all    Also list subagent and reviewer sessions
  --files  List every file that was opened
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

function print(r: ScanResult, all: boolean, files: boolean): void {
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

async function main(): Promise<void> {
  const args = new Set(process.argv.slice(2));
  if (args.has("--help") || args.has("-h")) {
    console.log(HELP);
    return;
  }
  const result = await scan();
  if (args.has("--json")) console.log(JSON.stringify(result, null, 2));
  else print(result, args.has("--all"), args.has("--files"));
}

main().catch((e: unknown) => {
  console.error(e instanceof Error ? e.message : e);
  process.exit(1);
});
