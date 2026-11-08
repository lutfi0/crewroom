import type { Session, ToolId } from "../model.js";

/** A pointer to one session, plus enough of it to stay readable after the tool deletes its history. */
export interface SessionRef {
  tool: ToolId;
  id: string;
  title?: string;
  /** Title, or the start of the first prompt when the tool keeps no title. Already redacted. */
  label?: string;
  startedAt?: string;
  origin?: string;
  userMessages: number;
}

export type Confidence = "high" | "medium" | "low";

/** A persistent crew member. Sessions are its past work; the tool used for each is just equipment. */
export interface CrewMember {
  id: string;
  name: string;
  role: string;
  summary: string;
  confidence: Confidence;
  /** Why these sessions belong together, in the model's words. */
  reason: string;
  sessions: SessionRef[];
  createdAt: string;
  updatedAt: string;
}

export interface Unplaced {
  session: SessionRef;
  reason: string;
}

export interface Crew {
  version: 1;
  members: CrewMember[];
  /** Sessions looked at and deliberately left out (one-off questions, setup chores). */
  unplaced: Unplaced[];
  updatedAt: string;
}

export function emptyCrew(now = new Date().toISOString()): Crew {
  return { version: 1, members: [], unplaced: [], updatedAt: now };
}

export function sessionRef(s: Session): SessionRef {
  return {
    tool: s.tool,
    id: s.id,
    title: s.title,
    label: (s.title ?? s.prompts[0] ?? "").slice(0, 80) || undefined,
    startedAt: s.startedAt,
    origin: s.origin,
    userMessages: s.userMessages,
  };
}

export function refKey(r: { tool: string; id: string }): string {
  return `${r.tool}:${r.id}`;
}

/** Every session the crew has already seen, placed or not. */
export function knownSessions(crew: Crew): Set<string> {
  const keys = new Set<string>();
  for (const m of crew.members) for (const s of m.sessions) keys.add(refKey(s));
  for (const u of crew.unplaced) keys.add(refKey(u.session));
  return keys;
}
