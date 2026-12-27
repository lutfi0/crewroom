/** The office as the person drew it: a grid of cells, each outside, open floor, break room or a room. Pure. */
import { CELL_H, CELL_W, type Spot } from "./plan.js";

/** One cell, in scene pixels. */
export const T = 16;
export const MAX = 80;
export const OUT = ".", COMMON = "-", BREAK = "*";

export interface Extra { id: string; kind: string; x: number; y: number }
export interface FloorMap {
  cols: number;
  rows: number;
  /** One string per row, one character per cell. Letters stand for rooms, see `rooms`. */
  cells: string[];
  rooms: Record<string, string>;
  /** "x,y,S" or "x,y,E": a door on the south or east side of that cell. */
  doors: string[];
  /** Top-left corners of desks, in pixels of the grid. */
  desks: Record<string, Spot>;
  styles: Record<string, { floor?: string; wall?: string }>;
  windows?: string;
  extra: Extra[];
  /** Furniture and decor the person took out. */
  hidden: string[];
}

export function blank(cols: number, rows: number, at: (cx: number, cy: number) => string): FloorMap {
  const w = Math.min(MAX, cols), h = Math.min(MAX, rows);
  const cells = Array.from({ length: h }, (_, y) => Array.from({ length: w }, (_, x) => at(x, y)).join(""));
  return { cols: w, rows: h, cells, rooms: {}, doors: [], desks: {}, styles: {}, extra: [], hidden: [] };
}

/** A saved map that can be drawn; anything else is ignored and the office draws itself. */
export function valid(m: unknown): m is FloorMap {
  const v = m as FloorMap | undefined;
  return !!v && v.cols > 0 && v.cols <= MAX && v.rows > 0 && v.rows <= MAX && Array.isArray(v.cells) && v.cells.length === v.rows
    && v.cells.every((r) => typeof r === "string" && r.length === v.cols)
    && !!v.rooms && !!v.desks && !!v.styles && Array.isArray(v.doors) && Array.isArray(v.extra) && Array.isArray(v.hidden);
}

export const cell = (m: FloorMap, cx: number, cy: number): string => m.cells[cy]?.[cx] ?? OUT;
export const areaAt = (m: FloorMap, x: number, y: number): string => cell(m, Math.floor(x / T), Math.floor(y / T));

/** The letter of a room, taking the next free one the first time. */
export function roomChar(m: FloorMap, id: string): string {
  const has = Object.keys(m.rooms).find((c) => m.rooms[c] === id);
  if (has) return has;
  const c = [..."abcdefghijklmnopqrstuvwxyz"].find((c) => !m.rooms[c]) ?? "z";
  m.rooms[c] = id;
  return c;
}

/** Whether a desk at `s` stands wholly on the floor of `area`. */
export function fits(m: FloorMap, area: string, s: Spot): boolean {
  return [[8, 24], [56, 24], [8, 56], [56, 56], [32, 40]].every(([dx, dy]) => areaAt(m, s.x + dx!, s.y + dy!) === area);
}

export const overlaps = (a: Spot, b: Spot) => Math.abs(a.x - b.x) < CELL_W && Math.abs(a.y - b.y) < CELL_H;

/** A place for each of `ids` on the floor of `area`: its saved one when it still works, else the next free one. */
export function placeInArea(m: FloorMap, ids: string[], area: string, used: Spot[]): (Spot | undefined)[] {
  const saved = ids.map((id) => {
    const p = m.desks[id];
    if (!p || !fits(m, area, p) || used.some((u) => overlaps(u, p))) return;
    used.push(p);
    return p;
  });
  return saved.map((p) => {
    if (p) return p;
    for (let y = 0; y < m.rows * T; y += T) {
      for (let x = 0; x < m.cols * T; x += T) {
        const at = { x, y };
        // The strip under an area's top edge is left for its sign.
        if (fits(m, area, at) && areaAt(m, x + 8, y - 8) === area && !used.some((u) => overlaps(u, at))) {
          used.push(at);
          return at;
        }
      }
    }
    return undefined;
  });
}

/** Fills the rectangle of cells between two corners. Doors that no longer part two areas are dropped. */
export function paint(m: FloorMap, ax: number, ay: number, bx: number, by: number, ch: string): FloorMap {
  const x0 = Math.max(0, Math.min(ax, bx)), x1 = Math.min(MAX - 1, Math.max(ax, bx));
  const y0 = Math.max(0, Math.min(ay, by)), y1 = Math.min(MAX - 1, Math.max(ay, by));
  if (x1 < 0 || y1 < 0) return m;
  const cols = ch === OUT ? m.cols : Math.max(m.cols, x1 + 1), rows = ch === OUT ? m.rows : Math.max(m.rows, y1 + 1);
  const cells = Array.from({ length: rows }, (_, y) =>
    Array.from({ length: cols }, (_, x) => (x >= x0 && x <= x1 && y >= y0 && y <= y1 ? ch : cell(m, x, y))).join(""),
  );
  const next = { ...m, cols, rows, cells };
  next.doors = m.doors.filter((d) => parts(next, d));
  return next;
}

/** Whether the edge a door names still parts two different places. */
function parts(m: FloorMap, door: string): boolean {
  const [x, y, side] = door.split(",");
  const cx = Number(x), cy = Number(y);
  const a = cell(m, cx, cy), b = side === "S" ? cell(m, cx, cy + 1) : cell(m, cx + 1, cy);
  return a !== b && a !== OUT && b !== OUT;
}

/** Adds or removes the door on the cell edge nearest to this point, when that edge is a wall between two areas. */
export function toggleDoor(m: FloorMap, x: number, y: number): FloorMap {
  const cx = Math.floor(x / T), cy = Math.floor(y / T);
  const edges: [number, string][] = [
    [Math.abs(y - (cy + 1) * T), `${cx},${cy},S`],
    [Math.abs(y - cy * T), `${cx},${cy - 1},S`],
    [Math.abs(x - (cx + 1) * T), `${cx},${cy},E`],
    [Math.abs(x - cx * T), `${cx - 1},${cy},E`],
  ];
  const door = edges.sort((a, b) => a[0] - b[0]).find(([, d]) => parts(m, d))?.[1];
  if (!door) return m;
  return { ...m, doors: m.doors.includes(door) ? m.doors.filter((d) => d !== door) : [...m.doors, door] };
}

/** A straight stretch of border between two places, on grid line `line`, over cells `from` up to `to`. */
export interface Edge { axis: "x" | "y"; line: number; from: number; to: number; before: string; after: string }

export function edges(m: FloorMap): Edge[] {
  const found: Edge[] = [];
  for (const axis of ["x", "y"] as const) {
    const [lines, along] = axis === "x" ? [m.cols, m.rows] : [m.rows, m.cols];
    for (let line = 0; line <= lines; line++) {
      let run: Edge | undefined;
      for (let i = 0; i < along; i++) {
        const before = axis === "x" ? cell(m, line - 1, i) : cell(m, i, line - 1);
        const after = axis === "x" ? cell(m, line, i) : cell(m, i, line);
        if (before === after) run = undefined;
        else if (run && run.before === before && run.after === after) run.to = i + 1;
        else found.push((run = { axis, line, from: i, to: i + 1, before, after }));
      }
    }
  }
  return found;
}

/** The border within `reach` pixels of a point of the grid, the nearest one. */
export function edgeAt(m: FloorMap, x: number, y: number, reach = 6): Edge | undefined {
  const off = (e: Edge) => {
    const [across, along] = e.axis === "x" ? [x, y] : [y, x];
    return along >= e.from * T && along < e.to * T ? Math.abs(across - e.line * T) : Infinity;
  };
  const best = edges(m).sort((a, b) => off(a) - off(b))[0];
  return best && off(best) <= reach ? best : undefined;
}

/** Pulls a border to another grid line: the area on the side it is pulled away from grows. Its doors come along. */
export function moveEdge(m: FloorMap, e: Edge, to: number): FloorMap {
  const line = Math.max(0, Math.min(MAX, to));
  if (line === e.line) return m;
  const side = e.axis === "x" ? "E" : "S";
  const doors = m.doors.map((d) => {
    const [x, y, s] = d.split(",");
    const [across, along] = e.axis === "x" ? [Number(x), Number(y)] : [Number(y), Number(x)];
    if (s !== side || across !== e.line - 1 || along < e.from || along >= e.to) return d;
    return e.axis === "x" ? `${line - 1},${y},E` : `${x},${line - 1},S`;
  });
  const [a, b] = line > e.line ? [e.line, line - 1] : [line, e.line - 1];
  const ch = line > e.line ? e.before : e.after;
  const next = { ...m, doors };
  return e.axis === "x" ? paint(next, a, e.from, b, e.to - 1, ch) : paint(next, e.from, a, e.to - 1, b, ch);
}

/** The map without rooms that were closed: their floor becomes open floor. */
export function withRooms(m: FloorMap, ids: string[]): FloorMap {
  const gone = Object.keys(m.rooms).filter((c) => !ids.includes(m.rooms[c]!));
  if (!gone.length) return m;
  const rooms = Object.fromEntries(Object.entries(m.rooms).filter(([c]) => !gone.includes(c)));
  const cells = m.cells.map((r) => [...r].map((c) => (gone.includes(c) ? COMMON : c)).join(""));
  const next = { ...m, rooms, cells };
  next.doors = m.doors.filter((d) => parts(next, d));
  return next;
}

/** More floor for an area that is out of space: a strip as tall as a desk under its lowest cells. */
export function makeRoom(m: FloorMap, area: string): FloorMap {
  let low = -1, left = m.cols, right = -1;
  m.cells.forEach((r, y) => [...r].forEach((c, x) => {
    if (c !== area) return;
    low = y;
    left = Math.min(left, x);
    right = Math.max(right, x);
  }));
  if (low < 0) {
    low = m.rows - 1;
    left = 0;
    right = -1;
  }
  return paint(m, left, low + 1, Math.max(right, left + 8), low + 5, area);
}
