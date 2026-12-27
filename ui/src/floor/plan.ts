import type { FloorMap } from "./map.js";
/** Where the desks stand on a stretch of floor. Pure: positions are relative to the area's top-left desk place. */
export const CELL_W = 64;
export const CELL_H = 74;
const STEP = 8;

export interface Spot { x: number; y: number }
/** The floor the person arranged, saved with the crew. Without a desk here, someone takes the next free place. */
export interface Floor {
  version: 1;
  desks: Record<string, Spot>;
  /** Desks standing upright: 1 with the person facing right, 2 facing left. */
  turns?: Record<string, 1 | 2>;
  /** Furniture and wall pieces the person moved, as a step away from where they stand on their own. */
  items?: Record<string, Spot>;
  /** The office as drawn by hand; without it the desks stand on the building Crewroom draws itself. */
  map?: FloorMap;
}

const overlaps = (a: Spot, b: Spot) => Math.abs(a.x - b.x) < CELL_W && Math.abs(a.y - b.y) < CELL_H;

/** A place for each of `ids`. `taken` are places no desk may stand on (the manager's board). */
export function placeDesks(ids: string[], cols: number, width: number, pins: Record<string, Spot>, taken: Spot[] = []): Spot[] {
  // shortcut: a window narrower than the saved floor pushes desks against its edge, where they may overlap.
  const maxX = Math.max(0, width - CELL_W);
  const used = [...taken];
  const pinned = ids.map((id) => {
    const p = pins[id];
    if (!p || !Number.isFinite(p.x) || !Number.isFinite(p.y)) return;
    const at = { x: Math.min(maxX, Math.max(0, p.x)), y: Math.min(5000, Math.max(0, p.y)) };
    // A place someone else already stands on counts as no place, so no desk ever hides another.
    if (used.some((u) => overlaps(u, at))) return;
    used.push(at);
    return at;
  });
  let k = 0;
  return pinned.map((p) => {
    if (p) return p;
    for (;;) {
      const at = { x: (k % cols) * CELL_W, y: Math.floor(k / cols) * CELL_H };
      k++;
      if (!used.some((u) => overlaps(u, at))) return at;
    }
  });
}

/**
 * Every desk's place after `id` was let go at `to`: where it was dropped, or swapped with the desk it was
 * dropped on. Undefined when there is no room there. All places are returned, so no other desk moves on its own.
 */
export function moveDesk(at: Record<string, Spot>, id: string, to: Spot, width: number, taken: Spot[] = []): Record<string, Spot> | undefined {
  const from = at[id];
  if (!from) return;
  // Steps are counted from where the desk stood, so a desk dragged straight along its row stays in line.
  const snap = (v: number, was: number, max: number) => Math.min(max, Math.max(0, was + Math.round((v - was) / STEP) * STEP));
  const drop = { x: snap(to.x, from.x, Math.max(0, width - CELL_W)), y: snap(to.y, from.y, 5000) };
  const hit = Object.keys(at).filter((o) => o !== id && overlaps(at[o]!, drop));
  if (taken.some((u) => overlaps(u, drop))) return;
  if (!hit.length) return { ...at, [id]: drop };
  const other = at[hit[0]!]!;
  // Dropped squarely enough on one desk: the two change places.
  if (hit.length === 1 && Math.abs(other.x - drop.x) < CELL_W / 2 && Math.abs(other.y - drop.y) < CELL_H / 2) return { ...at, [id]: other, [hit[0]!]: from };
}
