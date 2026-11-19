/** Small pixel-art toolkit: outlined boxes, grid sprites, color ramps and a bitmap font. */

export type Ctx = CanvasRenderingContext2D;

export const INK = "#2b1e1e";

export function px(c: Ctx, color: string, x: number, y: number, w = 1, h = 1): void {
  c.fillStyle = color;
  c.fillRect(Math.round(x), Math.round(y), w, h);
}

function rgb(hex: string): [number, number, number] {
  const n = parseInt(hex.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

/** Lighten (amt > 0) or darken (amt < 0) toward a warm white or a warm black. */
export function shade(hex: string, amt: number): string {
  const [r, g, b] = rgb(hex);
  const [tr, tg, tb] = amt >= 0 ? [255, 246, 225] : [43, 30, 30];
  const a = Math.abs(amt);
  const mix = (v: number, t: number) => Math.round(v + (t - v) * a);
  return `#${[mix(r, tr), mix(g, tg), mix(b, tb)].map((v) => v.toString(16).padStart(2, "0")).join("")}`;
}

/** A box with an ink outline, a lit top edge, a shaded bottom and right edge, and one glint pixel. */
export function obox(c: Ctx, x: number, y: number, w: number, h: number, base: string, opts: { glint?: boolean; flatTop?: boolean } = {}): void {
  px(c, INK, x, y, w, h);
  px(c, base, x + 1, y + 1, w - 2, h - 2);
  if (w > 3 && h > 3) {
    if (!opts.flatTop) px(c, shade(base, 0.28), x + 1, y + 1, w - 2, 1);
    px(c, shade(base, -0.22), x + 1, y + h - 2, w - 2, 1);
    px(c, shade(base, -0.12), x + w - 2, y + 1, 1, h - 2);
    if (opts.glint !== false) px(c, shade(base, 0.6), x + 2, y + 2, 1, 1);
  }
}

/** Draws a grid sprite. Each character maps to a color; "." is transparent. */
export function sprite(c: Ctx, rows: readonly string[], x: number, y: number, map: Record<string, string>, flip = false): void {
  for (let j = 0; j < rows.length; j++) {
    const row = rows[j]!;
    for (let i = 0; i < row.length; i++) {
      const ch = row[flip ? row.length - 1 - i : i]!;
      if (ch === ".") continue;
      const col = map[ch];
      if (col) px(c, col, x + i, y + j);
    }
  }
}

// ---------- bitmap font (uppercase, 5 px tall, diacritics drawn as marks) ----------

const G: Record<string, string[]> = {
  A: [".#.", "#.#", "###", "#.#", "#.#"], B: ["##.", "#.#", "##.", "#.#", "##."], C: [".##", "#..", "#..", "#..", ".##"],
  D: ["##.", "#.#", "#.#", "#.#", "##."], E: ["###", "#..", "##.", "#..", "###"], F: ["###", "#..", "##.", "#..", "#.."],
  G: [".##", "#..", "#.#", "#.#", ".##"], H: ["#.#", "#.#", "###", "#.#", "#.#"], I: ["###", ".#.", ".#.", ".#.", "###"],
  J: ["..#", "..#", "..#", "#.#", ".#."], K: ["#.#", "#.#", "##.", "#.#", "#.#"], L: ["#..", "#..", "#..", "#..", "###"],
  M: ["#...#", "##.##", "#.#.#", "#...#", "#...#"], N: ["#..#", "##.#", "#.##", "#..#", "#..#"], O: [".#.", "#.#", "#.#", "#.#", ".#."],
  P: ["##.", "#.#", "##.", "#..", "#.."], Q: [".#.", "#.#", "#.#", "#.#", ".##"], R: ["##.", "#.#", "##.", "#.#", "#.#"],
  S: [".##", "#..", ".#.", "..#", "##."], T: ["###", ".#.", ".#.", ".#.", ".#."], U: ["#.#", "#.#", "#.#", "#.#", "###"],
  V: ["#.#", "#.#", "#.#", "#.#", ".#."], W: ["#...#", "#...#", "#.#.#", "##.##", "#...#"], X: ["#.#", "#.#", ".#.", "#.#", "#.#"],
  Y: ["#.#", "#.#", ".#.", ".#.", ".#."], Z: ["###", "..#", ".#.", "#..", "###"],
  "0": ["###", "#.#", "#.#", "#.#", "###"], "1": [".#.", "##.", ".#.", ".#.", "###"], "2": ["##.", "..#", ".#.", "#..", "###"],
  "3": ["##.", "..#", ".#.", "..#", "##."], "4": ["#.#", "#.#", "###", "..#", "..#"], "5": ["###", "#..", "##.", "..#", "##."],
  "6": [".##", "#..", "###", "#.#", "###"], "7": ["###", "..#", ".#.", ".#.", ".#."], "8": ["###", "#.#", "###", "#.#", "###"],
  "9": ["###", "#.#", "###", "..#", "##."], "-": ["...", "...", "###", "...", "..."], ".": [".", ".", ".", ".", "#"],
  "'": ["#", "#", ".", ".", "."], "&": [".#.", "#.#", ".#.", "#.#", ".##"], "?": ["##.", "..#", ".#.", "...", ".#."],
  " ": ["..", "..", "..", "..", ".."],
};

interface Glyph { rows: string[]; above?: string; below?: boolean }

function glyph(ch: string): Glyph {
  const base = ch.normalize("NFD");
  const letter = base[0]!.toUpperCase();
  const marks = base.slice(1);
  if (ch === "ı" || ch === "I") return { rows: G.I! };
  if (ch === "İ") return { rows: G.I!, above: "dot" };
  if (ch === "ß") return { rows: G.S! };
  const rows = G[letter] ?? G["?"]!;
  return {
    rows,
    above: marks.includes("̈") ? "dots" : marks.includes("̆") || marks.includes("̌") ? "breve" : marks.includes("̇") ? "dot" : /[̀́̂̃]/.test(marks) ? "dot" : undefined,
    below: marks.includes("̧") || marks.includes("̨"),
  };
}

export function textWidth(text: string): number {
  let w = 0;
  for (const ch of text) w += glyph(ch).rows[0]!.length + 1;
  return Math.max(0, w - 1);
}

/** Draws text with its cap line at y. Marks use the two rows above and one below. */
export function text(c: Ctx, s: string, x: number, y: number, color: string): void {
  let cx = Math.round(x);
  for (const ch of s) {
    const g = glyph(ch);
    const w = g.rows[0]!.length;
    g.rows.forEach((row, j) => {
      for (let i = 0; i < row.length; i++) if (row[i] === "#") px(c, color, cx + i, y + j);
    });
    const mid = cx + Math.floor(w / 2);
    if (g.above === "dots") { px(c, color, cx, y - 2); px(c, color, cx + w - 1, y - 2); }
    if (g.above === "dot") px(c, color, mid, y - 2);
    if (g.above === "breve") { px(c, color, cx, y - 2); px(c, color, cx + w - 1, y - 2); px(c, color, mid, y - 1); }
    if (g.below) px(c, color, mid, y + 5);
    cx += w + 1;
  }
}
