import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { type Crew, emptyCrew } from "./staff/crew.js";

/**
 * Crewroom's own folder. This is the only place Crewroom writes.
 * Override with CREWROOM_HOME (tests, portable installs).
 */
export function dataDir(env: NodeJS.ProcessEnv = process.env, home = homedir()): string {
  return env.CREWROOM_HOME || join(home, ".crewroom");
}

export function crewFile(dir: string): string {
  return join(dir, "crew.json");
}

export async function loadCrew(dir: string): Promise<Crew> {
  let text: string;
  try {
    text = await readFile(crewFile(dir), "utf8");
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === "ENOENT") return emptyCrew();
    throw e;
  }
  const v = JSON.parse(text) as Crew;
  if (v.version !== 1 || !Array.isArray(v.members) || !Array.isArray(v.unplaced)) {
    throw new Error(`${crewFile(dir)} is not a crew file this version understands.`);
  }
  return v;
}

/** Writes atomically: a crash never leaves a half-written crew file. */
export async function saveCrew(dir: string, crew: Crew): Promise<void> {
  await mkdir(dir, { recursive: true });
  const file = crewFile(dir);
  const tmp = `${file}.tmp`;
  await writeFile(tmp, JSON.stringify(crew, null, 2) + "\n", "utf8");
  await rename(tmp, file);
}
