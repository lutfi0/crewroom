import type { MemberView, OfficeState, Presence, Visitor } from "@crewroom/core";
import { areaAt, edges, blank, BREAK, cell, makeRoom, COMMON, fits, type FloorMap, MAX, OUT, overlaps, placeInArea, roomChar, T, valid, withRooms } from "./floor/map.js";
import { CELL_H, CELL_W, type Floor, placeDesks, moveDesk, type Spot } from "./floor/plan.js";
import { type Ctx, INK, obox, px, shade, sprite, text, textWidth } from "./pixel.js";
import { type Outfit, type Palette, type Theme, type ThemeCustom, themeById } from "./themes.js";

/** Every scene pixel becomes SCALE × SCALE screen pixels. */
export const SCALE = 3;

const CREAM = "#fffbe6";
const STATE = { working: "#3cc49a", waiting: "#ffb02e", done: "#4f7cff", off: "#9a96b0", select: "#ffcc33" };

let TH: Theme = themeById("classic");
let P: Palette = TH.c;

/** Switches the office to a theme, with the person's own color changes on top. */
export function setTheme(id: string | undefined, custom: ThemeCustom = {}): Palette {
  TH = themeById(id);
  const c = { ...TH.c };
  if (custom.wall) Object.assign(c, { wall: custom.wall, wallDark: shade(custom.wall, -0.07) });
  if (custom.floor) Object.assign(c, { floorA: custom.floor, floorB: shade(custom.floor, -0.05), seam: shade(custom.floor, -0.25) });
  if (custom.furniture) {
    const f = custom.furniture;
    Object.assign(c, { desk: f, deskFront: shade(f, -0.2), table: shade(f, 0.35), shelf: shade(f, -0.12) });
  }
  if (custom.accent) {
    const a = custom.accent;
    Object.assign(c, { chair: a, couch: a, cushion: shade(a, 0.3), sign: shade(a, -0.35), rug: shade(a, 0.25), accent: a });
  }
  P = c;
  return P;
}

export function currentTheme(): { theme: Theme; palette: Palette } {
  return { theme: TH, palette: P };
}

const SKIN = ["#f6d5b8", "#eab894", "#cf9468", "#a86f48", "#734a33"];

export interface Look { skin: string; hair: string; shirt: string; pants: string; style: number; outfit: Outfit; accent: string; hat: string }

function hash(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619);
  return h >>> 0;
}

const portraits = new Map<string, string>();

/**
 * A member's face and shoulders for the side panel, as an image URL. Images, unlike canvases,
 * keep their pixels when the window is resized or the graphics context is lost.
 */
export function portrait(id: string, opts: { agent?: boolean } = {}): string {
  const key = `${TH.id}|${P.accent}|${id}|${opts.agent ? 1 : 0}`;
  const hit = portraits.get(key);
  if (hit) return hit;
  const off = document.createElement("canvas");
  off.width = 18;
  off.height = 18;
  const o = off.getContext("2d")!;
  o.fillStyle = shade(P.accent, 0.25);
  o.fillRect(0, 0, 18, 18);
  person(o, 2, 4, lookFor(id, !!opts.agent), { seated: true });
  if (opts.agent) badge(o, 2, 4);
  const url = off.toDataURL();
  portraits.set(key, url);
  return url;
}

/** A member's look in the current theme. Staff and freelancers dress differently. */
export function lookFor(id: string, staff = false): Look {
  const h = hash(id);
  const outfit = staff ? TH.outfit.staff : TH.outfit.free;
  let shirt = TH.shirts[(h >>> 7) % TH.shirts.length]!;
  let pants = TH.pants[(h >>> 13) % TH.pants.length]!;
  let accent = TH.shirts[(h >>> 21) % TH.shirts.length]!;
  if (accent === shirt) accent = TH.shirts[((h >>> 21) + 1) % TH.shirts.length]!;
  if (outfit === "armor") {
    accent = shirt;
    shirt = "#a9b1bf";
    pants = "#5a5f6a";
  }
  if (outfit === "spacesuit") {
    shirt = "#eef2f7";
    pants = "#d5dbe5";
  }
  if (outfit === "jumpsuit") pants = shirt;
  if (outfit === "hazmat") {
    shirt = "#e8c83a";
    pants = "#e8c83a";
  }
  if (outfit === "guard") {
    shirt = "#e8507a";
    pants = "#e8507a";
  }
  if (outfit === "fur") accent = "#7a6a5a";
  if (staff && TH.staffShirt) {
    shirt = TH.staffShirt;
    pants = TH.staffShirt;
  }
  if (outfit === "trooper") {
    shirt = "#eef0f2";
    pants = "#e2e4e8";
  }
  if (outfit === "chef") {
    shirt = "#f4f4f0";
    accent = "#c8302a";
  }
  const HATS: Partial<Record<Outfit, string>> = {
    sheriff: "#2b2b2b",
    cowboy: ["#8a5a2a", "#6b4a2b", "#c9a06a"][h % 3]!,
    porkpie: "#24232e",
    flatcap: ["#5a5048", "#4a4a52", "#6b5a48"][h % 3]!,
    peaky: ["#5a5048", "#4a4a52", "#6b5a48"][h % 3]!,
    fedora: ["#3a3a42", "#5a4a3a", "#2b2b30"][h % 3]!,
    pirate: ["#2b2b30", "#3a2618", "#5a1e1e"][h % 3]!,
    safari: "#d8c8a0",
    bellhop: shirt,
  };
  const hat = HATS[outfit] ?? "#e8c96a";
  return {
    skin: (TH.skins ?? SKIN)[h % (TH.skins ?? SKIN).length]!,
    hair: TH.hair[(h >>> 3) % TH.hair.length]!,
    shirt,
    pants,
    style: (h >>> 17) % 4,
    outfit,
    accent,
    hat,
  };
}

function visitorLook(): Look {
  return { skin: "#e3cdb4", hair: "#7c7889", shirt: TH.visitor, pants: "#5b5f7a", style: 0, outfit: "casual", accent: TH.visitor, hat: TH.visitor };
}

// ---------- people ----------

/** 14 × 21 front-facing person. Rows 0-13 are the upper body used when seated. */
const BODY = [
  "...oooooooo...",
  "..ohhhhhHHho..",
  "..ohhhhhhhho..",
  "..ohssssssho..",
  "..osssssssso..",
  "..ossessesso..",
  "..osssssssSo..",
  "...oSsmmsSo...",
  "....oooooo....",
  "..occcnnccco..",
  ".occcccccccCo.",
  ".ocCcccccccCo.",
  ".ocCcccccccCo.",
  ".osCcccccccso.",
  "..oCCCCCCCCo..",
  "..oppppppppo..",
  "..opppPppppo..",
  "..opppoopppo..",
  "..opppoopppo..",
  "..okkkookkko..",
  "..oooo..oooo..",
];

/** Hair overlays per style, drawn over the body. */
const HAIR_STYLES: string[][] = [
  [],
  ["", "", "", "..oh......ho..", "..oh......ho..", "..oh......ho..", "..oh......ho..", "...h......h..."],
  ["....oHHo......", "...ohhho......"],
  ["", "", "..ohhhhhhhho..", "..ohhhhhhhho.."],
];

/** An outfit piece drawn over the body; `dy` is the body row it starts at (negative is above the head). */
interface Piece { dy: number; rows: string[] }

const HAT = ["....oooooo....", "...oHHHHHHo...", "...obbbbbbo...", ".oooHHHHHHooo.", "oHHHHHHHHHHHHo", ".oooooooooooo."];

const OUTFITS: Record<Outfit, Piece[]> = {
  casual: [],
  bow: [{ dy: -1, rows: ["........oKoKo.", "........oKKKo.", "........oKoKo."] }],
  sailor: [
    { dy: -2, rows: ["....oooooo....", "...oWWWWWWo...", "..oNNNNNNNNo.."] },
    { dy: 10, rows: ["..WWWWWWWWWW..", "", "..WWWWWWWWWW.."] },
  ],
  suit: [{ dy: 9, rows: [".....wTTw.....", "......TT......", "......TT......", "......TT......", ".......T......"] }],
  headphones: [{ dy: -1, rows: ["...oZZZZZZo..."] }, { dy: 3, rows: [".oZ........Zo.", ".oZ........Zo.", ".oZ........Zo."] }],
  cyber: [{ dy: 5, rows: ["..ovVVVVVVVo.."] }, { dy: 9, rows: ["...V......V..."] }],
  linen: [{ dy: 5, rows: ["...oSSooSSo..."] }],
  strawhat: [{ dy: -2, rows: [".....oooo.....", "....oYYYYo....", "..ooYbbbbYoo..", ".oYYYYYYYYYYo.", "..oooooooooo.."] }],
  scavenger: [{ dy: 2, rows: ["..ogGGggGGgo.."] }, { dy: 6, rows: ["..oBBBBBBBBo..", "...oBBBBBBo..."] }],
  goggles: [{ dy: 2, rows: ["..ogGGggGGgo.."] }, { dy: 9, rows: ["..BBB.........", ".BBB.........."] }],
  armor: [
    { dy: -1, rows: ["......PP......", "...oooooooo...", "..oMMMMMMMMo..", "..oMmMMMMmMo..", "..oM......Mo..", "..oM......Mo..", "..om......mo.."] },
    { dy: 10, rows: [".....TTTT.....", ".....TTTT.....", ".....TYYT.....", ".....TTTT.....", ".....TTTT....."] },
  ],
  robe: [
    { dy: 0, rows: ["...oooooooo...", "..oRRRRRRRRo..", ".oRRRRRRRRRRo.", ".oRR......RRo.", ".oR........Ro.", ".oR........Ro.", ".oR........Ro.", ".oRR......RRo.", "..oRRR..RRRo.."] },
    { dy: 14, rows: ["..oYYYYYYYYo..", "..oRRRRRRRRo..", "..oRRRRRRRRo..", "..oRRRRRRRRo..", "..orRRRRRRro..", "..oRRRRRRRRo..", "..oooooooooo.."] },
  ],
  spacesuit: [{ dy: 11, rows: ["......123....."] }],
  jumpsuit: [{ dy: 10, rows: [".........1...."] }, { dy: 14, rows: ["..oYYYYYYYYo.."] }],
  cowboy: [{ dy: -3, rows: HAT }, { dy: 9, rows: [".....BBBB....."] }],
  sheriff: [
    { dy: -3, rows: HAT },
    { dy: 10, rows: ["..vvY.....vv..", "..vYYY....vv..", "..vvY.....vv..", "..vv......vv.."] },
  ],
  hazmat: [
    { dy: 0, rows: ["...oooooooo...", "..oRRRRRRRRo..", ".oRRRRRRRRRRo.", ".oRR......RRo.", ".oRGGGGGGGGRo.", ".oRGGGGGGGGRo.", ".oR.ZZZZZZ.Ro.", ".oRRZZZZZZRRo.", "..oRRRZZRRRo.."] },
    { dy: 10, rows: ["......ZZ......"] },
  ],
  porkpie: [
    { dy: -2, rows: ["...oooooooo...", "..oHHHHHHHHo..", ".ooobbbbbbooo.", "oHHHHHHHHHHHHo", ".oooooooooooo."] },
    { dy: 5, rows: ["...oGGooGGo..."] },
    { dy: 8, rows: ["......gg......"] },
  ],
  fur: [
    { dy: 8, rows: ["..ffFffFffFf..", ".fFffffffffFf.", "ffFfFffffFfFff"] },
    { dy: 11, rows: ["X............X", "X............X", "X............X"] },
  ],
  guard: [
    { dy: 0, rows: ["...oooooooo...", "..oRRRRRRRRo..", ".oRRRRRRRRRRo.", ".oRZZZZZZZZRo.", ".oRZZZZZZZZRo.", ".oRZZZZZZZZRo.", ".oRZZZZZZZZRo.", ".oRRZZZZZZRRo.", "..oRRR..RRRo.."] },
    { dy: 14, rows: ["..oZZZZZZZZo.."] },
  ],
  tracksuit: [{ dy: 9, rows: ["......WW......", "........WWW...", "........WZW...", "........WWW..."] }],
  redsuit: [{ dy: 9, rows: [".....ZZZZ....."] }],
  redmask: [
    { dy: 0, rows: ["...oooooooo...", "..oRRRRRRRRo..", ".oRRRRRRRRRRo.", ".oRWWWWWWWWRo.", ".oRWWWWWWWWRo.", ".oRWWoWWoWWRo.", ".oRWZWWWWZWRo.", ".oRRZZWWZZRRo.", "..oRRWWWWRRo.."] },
    { dy: 9, rows: [".....ZZZZ....."] },
  ],
  flatcap: [{ dy: -1, rows: ["...oooooooo...", "..oHHHHHHHHo..", ".oHHHHHHHHHHoo", "..ooooooooooo."] }],
  peaky: [
    { dy: -1, rows: ["...oooooooo...", "..oHHHHHHHHo..", ".oHHHHHHHHHHoo", "..ooooooooooo."] },
    { dy: 10, rows: ["..vv......vv..", "..vv......vv..", "..vvYY....vv..", "..vv......vv.."] },
  ],
  fedora: [
    { dy: -3, rows: ["....oooooo....", "...oHHHHHHo...", "...obbbbbbo...", "..oHHHHHHHHo..", ".oooooooooooo."] },
    { dy: 9, rows: [".....wTTw.....", "......TT......", "......TT......", "......TT......", ".......T......"] },
  ],
  shades: [{ dy: 5, rows: ["...oSSoSSo...."] }, { dy: 9, rows: [".....wZZw.....", "......ZZ......", "......ZZ......", "......ZZ......"] }],
  leather: [{ dy: 5, rows: ["...oSSoSSo...."] }, { dy: 9, rows: ["...XXw..wXX...", "....XX..XX....", ".....X..X.....", ".....X..X....."] }],
  pirate: [
    { dy: -2, rows: ["..o..oooo..o..", ".oHooHHHHooHo.", ".oHHHHHHHHHHo.", "..oooYYYYooo.."] },
    { dy: 4, rows: ["..Z..........."] },
    { dy: 5, rows: ["..ZZZZ........"] },
  ],
  chef: [
    { dy: -5, rows: ["...oooooooo...", "..oWWWWWWWWo..", "..oWWWwWWWWo..", "...oWWWWWWo...", "...oWWWWWWo...", "...owwwwwwo..."] },
    { dy: 9, rows: [".....TTTT.....", "......TT......", "....o....o....", "", "....o....o...."] },
  ],
  bellhop: [
    { dy: -2, rows: ["....oooooo....", "....oHHHHo....", "....oYYYYo....", "....oooooo...."] },
    { dy: 10, rows: [".....Y..Y.....", "", ".....Y..Y.....", "", ".....Y..Y....."] },
  ],
  safari: [
    { dy: -3, rows: [".....oooo.....", "...oHHHHHHo...", "..oHHHHHHHHo..", ".oHbbbbbbbbHo.", ".oooooooooooo."] },
    { dy: 10, rows: ["..oo......oo..", "..oo......oo.."] },
  ],
  tux: [{ dy: 9, rows: [".....WWWW.....", ".....ZWWZ.....", "....ZZwwZZ....", ".....WWWW.....", "......o.......", "......o......."] }],
  labcoat: [{ dy: 9, rows: ["..WWWw..wWWW..", ".oWWWW..WWWWo.", ".oWWWW..WWWWo.", ".oWWWw..wWWWo.", ".oWWWW..WWWWo.", "..oWWW..WWWo..", "..oWWW..WWWo..", "..oWWW..WWWo.."] }],
  puffer: [{ dy: 9, rows: ["..rRRR..RRRr..", ".oRRRR..RRRRo.", ".orRRR..RRRro.", ".oRRRR..RRRRo.", ".orRRR..RRRro."] }],
  trooper: [
    { dy: 0, rows: ["...oooooooo...", "..oWWWWWWWWo..", ".oWWWWWWWWWWo.", ".oWWZZWWZZWWo.", ".oWZZZWWZZZWo.", ".oWWWWWWWWWWo.", ".oWWZWWWWZWWo.", ".oWWZZZZZZWWo.", "..oWWWWWWWWo.."] },
    { dy: 10, rows: ["....oZZZZo....", ".....oZZo....."] },
    { dy: 14, rows: ["..oZZZZZZZZo.."] },
  ],
};

const HIDES_HAIR = new Set<Outfit>(["armor", "robe", "hazmat", "guard", "redmask", "trooper"]);

function colors(l: Look, opts: { sleep?: boolean }): Record<string, string> {
  return {
    o: INK, h: l.hair, H: shade(l.hair, 0.3), s: l.skin, S: shade(l.skin, -0.14), n: shade(l.skin, -0.1),
    e: opts.sleep ? shade(l.skin, -0.35) : INK, m: shade(l.skin, -0.32),
    c: l.shirt, C: shade(l.shirt, -0.22), p: l.pants, P: shade(l.pants, 0.2), k: "#2b2b38",
  };
}

function outfitColors(l: Look): Record<string, string> {
  return {
    o: INK, w: CREAM, W: "#ffffff", T: l.accent, N: "#16365e", K: "#ff5fa2", Z: "#2b2b38",
    V: "#00f0ff", v: "#c8fdff", S: "#1a1a22", Y: "#e8c96a", b: l.accent === l.hat ? "#c0392b" : l.accent,
    G: "#7fd6ff", g: "#3a2a1a", B: l.accent, M: "#c3c9d4", m: "#8a91a0", P: "#d43a3a",
    R: l.shirt, r: shade(l.shirt, -0.22), H: l.hat, "1": "#e05a4a", "2": "#4ac07a", "3": "#4a8ae0",
    f: "#9a8a78", F: "#6b5a48", X: "#2b2b30",
  };
}

interface Pose { seated?: boolean; sleep?: boolean; wave?: boolean; type?: number; bob?: number }

/** Draws a person with the top-left of the sprite at (x, y). */
function person(c: Ctx, x: number, y: number, look: Look, pose: Pose = {}): void {
  const y0 = y + (pose.bob ?? 0);
  const rows = pose.seated ? BODY.slice(0, 14) : BODY;
  const map = colors(look, pose);
  if (!pose.seated) px(c, "rgba(43,30,30,0.25)", x + 2, y + 20, 10, 2);
  sprite(c, rows, x, y0, map);
  if (!HIDES_HAIR.has(look.outfit)) sprite(c, HAIR_STYLES[look.style]!, x, y0 - (look.style === 2 ? 2 : 0), map);
  if (pose.sleep) {
    px(c, map.s!, x + 5, y0 + 5, 1, 1);
    px(c, map.s!, x + 8, y0 + 5, 1, 1);
    px(c, map.m!, x + 4, y0 + 5, 2, 1);
    px(c, map.m!, x + 8, y0 + 5, 2, 1);
  }
  const om = outfitColors(look);
  // The sheriff's vest uses "v", which the visor also uses; give the vest its own color here.
  if (look.outfit === "sheriff" || look.outfit === "peaky") om.v = "#4a2f1a";
  if (look.outfit === "hazmat") om.G = "rgba(200,235,255,0.75)";
  if (look.outfit === "puffer") Object.assign(om, { R: "#d9472e", r: "#a8321e" });
  if (look.outfit === "tracksuit" && TH.id === "invoice") om.W = "#1a1a1e";
  for (const piece of OUTFITS[look.outfit]) {
    const keep = pose.seated ? piece.rows.slice(0, Math.max(0, 14 - piece.dy)) : piece.rows;
    sprite(c, keep, x, y0 + piece.dy, om);
  }
  if (look.outfit === "linen" && pose.sleep) px(c, map.s!, x + 4, y0 + 5, 6, 1);
  if (look.outfit === "spacesuit") helmet(c, x, y0);
  // The machine shows through: one red eye behind the shades.
  if (look.outfit === "leather" && TH.id === "finisher" && Math.floor(look.style) % 2 === 0) px(c, "#ff2a2a", x + 7, y0 + 5, 2, 1);
  // The guards' masks carry one of three shapes.
  if (look.outfit === "guard") {
    const w = "#f2f2f2";
    const shape = look.style % 3;
    if (shape === 0) sprite(c, [".o.", "o.o", ".o."], x + 6, y0 + 4, { o: w });
    else if (shape === 1) sprite(c, ["..o..", ".o.o.", "ooooo"], x + 5, y0 + 4, { o: w });
    else sprite(c, ["ooo", "o.o", "ooo"], x + 6, y0 + 4, { o: w });
  }
  if (pose.type !== undefined) {
    const t = pose.type % 2;
    px(c, map.s!, x + 3 + t, y0 + 13, 2, 1);
    px(c, map.s!, x + 9 - t, y0 + 13, 2, 1);
  }
  if (pose.wave) sprite(c, ["..oo", ".oso", ".oco", "oCo.", "oco."], x + 11, y0 + 5, map);
}

/** A glass space helmet around the head. */
function helmet(c: Ctx, x: number, y: number): void {
  const hx = x + 1, hy = y - 2, hw = 12, hh = 12;
  px(c, "rgba(190,225,255,0.3)", hx + 1, hy + 1, hw - 2, hh - 2);
  const rim = "#e6ebf2";
  px(c, INK, hx + 2, hy - 1, hw - 4, 1);
  px(c, rim, hx + 2, hy, hw - 4, 1);
  px(c, INK, hx - 1, hy + 2, 1, hh - 4);
  px(c, INK, hx + hw, hy + 2, 1, hh - 4);
  px(c, rim, hx, hy + 1, 1, hh - 2);
  px(c, rim, hx + hw - 1, hy + 1, 1, hh - 2);
  px(c, rim, hx + 1, hy + 1, 1, 1);
  px(c, rim, hx + hw - 2, hy + 1, 1, 1);
  px(c, rim, hx + 1, hy + hh - 1, hw - 2, 1);
  px(c, "#ffffff", hx + 2, hy + 2, 2, 1);
  px(c, "#ffffff", hx + 2, hy + 3, 1, 1);
}

function bubble(c: Ctx, cx: number, y: number, kind: "!" | "?" | "z" | "…" | "battery" | "check", t: number): void {
  const b = kind === "!" || kind === "?" ? Math.round(Math.sin(t / 160)) : 0;
  const x = cx - 5, yy = y + b;
  px(c, INK, x, yy, 11, 9);
  px(c, CREAM, x + 1, yy + 1, 9, 7);
  px(c, INK, cx - 1, yy + 9, 3, 1);
  px(c, INK, cx, yy + 10, 1, 1);
  px(c, CREAM, cx, yy + 9, 1, 1);
  if (kind === "!") { px(c, "#e0632f", cx, yy + 2, 1, 3); px(c, "#e0632f", cx, yy + 6, 1, 1); }
  if (kind === "?") text(c, "?", cx - 1, yy + 2, "#4f7cff");
  if (kind === "z") text(c, "Z", cx - 1, yy + 2, "#6b6f8e");
  if (kind === "check") {
    const g = "#3c8f5a";
    for (const [dx, dy] of [[-3, 4], [-2, 5], [-1, 6], [0, 5], [1, 4], [2, 3], [3, 2]] as const) px(c, g, cx + dx, yy + dy, 1, 1);
  }
  if (kind === "battery") {
    px(c, INK, x + 2, yy + 2, 6, 5);
    px(c, CREAM, x + 3, yy + 3, 4, 3);
    px(c, INK, x + 8, yy + 3, 1, 3);
    px(c, Math.floor(t / 400) % 2 ? "#e0632f" : CREAM, x + 3, yy + 3, 1, 3);
  }
  if (kind === "…") for (let i = 0; i < 3; i++) px(c, Math.floor(t / 250) % 3 === i ? INK : "#b9b4c9", x + 3 + i * 2, yy + 4, 1, 1);
}

// ---------- desk devices ----------

function screenColor(state: Presence): string {
  return state === "working" ? P.screenOn : state === "waiting" ? P.screenWait : state === "done" ? P.screenDone : P.screenOff;
}

const MONITOR = [
  "oooooooooooooooo",
  "obbbbbbbbbbbbbbo",
  "obxxxxxxxxxxxxbo",
  "obxxxxxxxxxxxxbo",
  "obxxxxxxxxxxxxbo",
  "obxxxxxxxxxxxxbo",
  "obxxxxxxxxxxxxbo",
  "obxxxxxxxxxxxxbo",
  "obbbbbbbbbbbbbBo",
  "oooooooooooooooo",
  "......obbo......",
  ".....oBBBBo.....",
  ".....oooooo.....",
];

/** What the screen shows: moving lines while working, a mark while waiting, a tick when done. */
function screenContent(c: Ctx, x: number, y: number, w: number, state: Presence, t: number): void {
  if (state === "working") {
    for (let i = 0; i < 4; i++) {
      const len = Math.min(w - 2, 3 + ((Math.floor(t / 180) + i * 5) % 8));
      px(c, P.screenLine, x + 1 + (i % 2), y + 1 + Math.floor(i * 1.5), len, 1);
    }
  } else if (state === "waiting") {
    const mid = x + Math.floor(w / 2) - 1;
    px(c, shade(P.screenWait, -0.45), mid, y + 1, 2, 3);
    px(c, shade(P.screenWait, -0.45), mid, y + 5, 2, 1);
  } else if (state === "done") {
    const mid = x + Math.floor(w / 2);
    for (const [dx, dy] of [[-2, 3], [-1, 4], [0, 3], [1, 2], [2, 1]] as const) px(c, shade(P.screenDone, -0.45), mid + dx, y + dy, 1, 1);
  }
}

function monitor(c: Ctx, x: number, y: number, state: Presence, t: number, rusty = false): void {
  sprite(c, MONITOR, x, y, { o: INK, b: P.bezel, B: shade(P.bezel, 0.25), x: screenColor(state) });
  screenContent(c, x + 2, y + 2, 12, state, t);
  px(c, "rgba(255,255,255,0.35)", x + 11, y + 2, 2, 1);
  px(c, "rgba(255,255,255,0.2)", x + 12, y + 3, 1, 1);
  if (rusty) {
    // A cracked screen held together with tape.
    for (const [dx, dy] of [[9, 2], [8, 3], [8, 4], [7, 5], [6, 6], [6, 7]] as const) px(c, "rgba(20,15,10,0.6)", x + dx, y + dy, 1, 1);
    px(c, "#b8b0a0", x, y + 1, 4, 2);
    px(c, "#9a3a1a", x + 13, y + 7, 2, 1);
    px(c, "#9a3a1a", x + 3, y + 8, 1, 1);
  }
}

function keyboard(c: Ctx, x: number, y: number): void {
  obox(c, x, y, 14, 4, P.keyboard, { glint: false });
  for (let k = 0; k < 5; k++) px(c, shade(P.keyboard, -0.25), x + 2 + k * 2, y + 1, 1, 1);
}

function crt(c: Ctx, x: number, y: number, state: Presence, t: number): void {
  obox(c, x + 1, y + 2, 17, 15, P.bezel);
  px(c, shade(P.bezel, -0.25), x + 3, y + 4, 13, 10);
  px(c, screenColor(state), x + 4, y + 5, 11, 8);
  screenContent(c, x + 4, y + 5, 11, state, t);
  px(c, "rgba(255,255,255,0.3)", x + 12, y + 5, 2, 1);
  px(c, shade(P.bezel, -0.2), x + 4, y + 15, 3, 1);
  px(c, state === "off" ? "#5a5a5a" : "#7cff7c", x + 14, y + 15, 1, 1);
}

function hologram(c: Ctx, x: number, y: number, w: number, h: number, state: Presence, t: number): void {
  const col = state === "off" ? shade(P.screenOn, -0.55) : screenColor(state);
  const flicker = Math.floor(t / 90) % 29 === 0;
  c.globalAlpha = flicker ? 0.25 : 0.45;
  px(c, col, x, y, w, h);
  c.globalAlpha = flicker ? 0.4 : 0.85;
  px(c, shade(col, 0.4), x, y, w, 1);
  px(c, shade(col, 0.4), x, y + h - 1, w, 1);
  px(c, shade(col, 0.4), x, y, 1, h);
  px(c, shade(col, 0.4), x + w - 1, y, 1, h);
  c.globalAlpha = 1;
  if (state !== "off") screenContent(c, x + 1, y + 1, w - 2, state, t);
}

/** Staff desk device and the thing in front of the person, in the area the monitor used to fill. */
function staffDevice(c: Ctx, x: number, y: number, pres: Presence, t: number): void {
  switch (TH.device) {
    case "monitor":
    case "terminal":
      monitor(c, x + 6, y + 14, pres, t, TH.device === "terminal");
      keyboard(c, x + 26, y + 28);
      return;
    case "crt":
      crt(c, x + 4, y + 10, pres, t);
      keyboard(c, x + 26, y + 28);
      return;
    case "holo":
      obox(c, x + 8, y + 23, 12, 4, P.bezel, { glint: false });
      c.globalAlpha = 0.25;
      px(c, P.screenOn, x + 10, y + 21, 8, 2);
      c.globalAlpha = 1;
      hologram(c, x + 4, y + 9, 20, 12, pres, t);
      c.globalAlpha = 0.7;
      px(c, P.keyboard, x + 26, y + 29, 14, 2);
      c.globalAlpha = 1;
      for (let k = 0; k < 6; k++) px(c, shade(P.keyboard, 0.5), x + 27 + k * 2, y + 29, 1, 1);
      return;
    case "book": {
      // A candle and an open book; the candle shows the state.
      const parchment = "#f1e2b8";
      if (pres === "off") {
        obox(c, x + 6, y + 22, 16, 5, "#6b2a1a");
        px(c, "#d4a93a", x + 13, y + 23, 2, 3);
      } else {
        obox(c, x + 4, y + 21, 10, 6, parchment, { glint: false });
        obox(c, x + 13, y + 21, 10, 6, parchment, { glint: false });
        px(c, shade(parchment, -0.3), x + 13, y + 22, 1, 4);
        const lines = pres === "working" ? 1 + (Math.floor(t / 500) % 4) : 4;
        for (let i = 0; i < lines; i++) px(c, P.screenLine, i < 2 ? x + 6 : x + 15, y + 22 + (i % 2) * 2, 6, 1);
        if (pres === "done") px(c, "#b02a2a", x + 19, y + 24, 2, 2);
      }
      px(c, INK, x + 19, y + 14, 4, 8);
      px(c, CREAM, x + 20, y + 15, 2, 7);
      if (pres !== "off") {
        const f = Math.floor(t / 140) % 2;
        const flame = pres === "waiting" ? P.screenWait : P.screenOn;
        px(c, flame, x + 20, y + 11 + f, 2, 3 - f);
        px(c, "#fff4c0", x + 20, y + 13, 1, 1);
        if (pres === "waiting") px(c, flame, x + 19, y + 12, 4, 1);
      } else {
        px(c, "rgba(200,200,200,0.6)", x + 21, y + 11 - (Math.floor(t / 400) % 3), 1, 2);
      }
      // Inkwell and quill.
      obox(c, x + 41, y + 25, 5, 4, "#2b2b38", { glint: false });
      const q = pres === "working" ? Math.floor(t / 200) % 2 : 0;
      for (let i = 0; i < 5; i++) px(c, i < 3 ? "#ffffff" : "#d8d3cc", x + 37 + i - q, y + 20 + i, 2, 1);
      return;
    }
    case "typewriter": {
      // An oil lamp shows the state; the typewriter sits in front of the person.
      obox(c, x + 7, y + 22, 9, 5, "#c9a03a", { glint: false });
      const lamp = pres === "off" ? "#6b5a3a" : screenColor(pres);
      c.globalAlpha = 0.55;
      px(c, lamp, x + 8, y + 13, 7, 9);
      c.globalAlpha = 1;
      px(c, INK, x + 8, y + 13, 7, 1);
      px(c, INK, x + 7, y + 14, 1, 8);
      px(c, INK, x + 15, y + 14, 1, 8);
      if (pres !== "off") px(c, "#fff4c0", x + 11, y + 17 + (Math.floor(t / 160) % 2), 1, 3);
      const carriage = pres === "working" ? Math.floor(t / 220) % 4 : 0;
      obox(c, x + 28 - carriage, y + 21, 9, 7, "#fffdf2", { glint: false });
      const lines = pres === "working" ? 1 + (Math.floor(t / 600) % 3) : pres === "off" ? 0 : 3;
      for (let i = 0; i < lines; i++) px(c, "#3a2a1a", x + 30 - carriage, y + 22 + i * 2, 5, 1);
      obox(c, x + 24, y + 26, 17, 6, P.bezel);
      for (let k = 0; k < 6; k++) px(c, "#d8d3cc", x + 26 + k * 2, y + 28, 1, 1);
      px(c, "#c9a03a", x + 24, y + 26, 2, 1);
      return;
    }
  }
}

/** What a freelancer brings to the shared table. */
function freeDevice(c: Ctx, x: number, y: number, pres: Presence, t: number): void {
  switch (TH.device) {
    case "holo":
      px(c, P.bezel, x + 26, y + 26, 12, 1);
      hologram(c, x + 27, y + 19, 10, 7, pres, t);
      return;
    case "book": {
      const parchment = "#f1e2b8";
      obox(c, x + 25, y + 23, 14, 4, parchment, { glint: false });
      px(c, "#8a5a2a", x + 24, y + 22, 2, 6);
      px(c, "#8a5a2a", x + 38, y + 22, 2, 6);
      const lines = pres === "working" ? 1 + (Math.floor(t / 500) % 3) : pres === "off" ? 0 : 3;
      for (let i = 0; i < lines; i++) px(c, P.screenLine, x + 27 + i * 3, y + 24, 2, 1);
      return;
    }
    case "typewriter":
      obox(c, x + 27, y + 22, 10, 5, "#fffdf2", { glint: false });
      for (let i = 0; i < (pres === "working" ? 1 + (Math.floor(t / 500) % 2) : 2); i++) px(c, "#6b6b6b", x + 29, y + 23 + i * 2, 5, 1);
      px(c, "#e8b43a", x + 34, y + 21, 1, 5);
      return;
    default: {
      const screen = screenColor(pres);
      sprite(c, ["oooooooooooo", "obxxxxxxxxbo", "obxxxxxxxxbo", "obxxxxxxxxbo", "obxxxxxxxxbo", "oooooooooooo", "oKKKKKKKKKKKo", "ooooooooooooo"], x + 26, y + 20, { o: INK, b: P.bezel, x: screen, K: P.keyboard });
      if (pres === "working") for (let i = 0; i < 2; i++) px(c, P.screenLine, x + 28, y + 22 + i * 2, 3 + ((Math.floor(t / 180) + i * 4) % 6), 1);
    }
  }
}

// ---------- furniture and decor ----------

const CHAIR = [
  ".oooooooooooo.",
  "oCHHCCCCCCCCDo",
  "oCHCCCCCCCCCDo",
  "oCCCCCCCCCCCDo",
  "oCCCCCCCCCCCDo",
  "oCCCCCCCCCCCDo",
  "oDCCCCCCCCCCDo",
  ".oDDDDDDDDDDo.",
  "..oooooooooo..",
  "......oo......",
  "......oo......",
  "......oo......",
  "......oo......",
];

const PLANT = [
  "....oo..oo....",
  "...oLLoollo...",
  "..oLlLLoLLLo..",
  ".oLLLlLLLlLLo.",
  "oLlLLLLlLLLLLo",
  "oLLLlLLLLLlLLo",
  ".oLLLLlLLLLLo.",
  "..ooLLLLLLoo..",
  "....oddddo....",
  "...oQQQQQQo...",
  "...oqqqqqQo...",
  "...oqqqqqQo...",
  "....oqqqQo....",
  ".....oooo.....",
];

const CACTUS = [
  "......oo......",
  ".....oLlo.....",
  "..oo.oLLo.....",
  ".oLlooLLo.oo..",
  ".oLLLLLlooLlo.",
  "..ooLLLLLLLlo.",
  "....oLLlLoooo.",
  "....oLLLLo....",
  "...ooooooo....",
  "...oQQQQQQo...",
  "...oqqqqqQo...",
  "...oqqqqqQo...",
  "....oqqqQo....",
  ".....oooo.....",
];

const DEAD = [
  "..o......o....",
  "...o..o.o.....",
  "....o.oo...o..",
  ".o...oo...o...",
  "..oo.oo..o....",
  "....ooo.o.....",
  ".....ooo......",
  "......oo......",
  "....oddddo....",
  "...oQQQQQQo...",
  "...oqqqqqQo...",
  "...oqqqqqQo...",
  "....oqqqQo....",
  ".....oooo.....",
];

function plant(c: Ctx, x: number, y: number): void {
  const rows = TH.plant === "cactus" ? CACTUS : TH.plant === "dead" ? DEAD : PLANT;
  sprite(c, rows, x, y, { o: TH.plant === "dead" ? "#4a3a2a" : INK, L: P.leaf, l: shade(P.leaf, 0.35), d: "#5a3a22", Q: shade(P.pot, 0.25), q: P.pot });
}

function shelf(c: Ctx, x: number, y: number, w: number, h: number, seed: number): void {
  obox(c, x, y, w, h, P.shelf);
  const books = TH.id === "space" ? ["#5ad1ff", "#ff7a3a", "#e6ebf2", "#9b8cff"] : TH.id === "wasteland" ? ["#6b5a3a", "#5c6b3a", "#8a4f2a", "#4a4a42", "#9a9488"] : ["#4f7cff", "#e0605a", "#45b07c", "#e8b43a", "#b45cd6", "#2fb5c9", "#fffbe6"];
  let k = seed;
  for (let sy = y + 2; sy + 8 < y + h; sy += 9) {
    px(c, shade(P.shelf, -0.35), x + 1, sy + 7, w - 2, 1);
    let bx = x + 2;
    while (bx < x + w - 4) {
      k = (Math.imul(k, 1103515245) + 12345) >>> 0;
      const bw = 2 + (k % 2);
      const bh = 5 + ((k >>> 4) % 3);
      if ((k >>> 8) % 7 === 0) { bx += 2; continue; }
      const col = books[(k >>> 10) % books.length]!;
      px(c, col, bx, sy + 7 - bh, bw, bh);
      px(c, shade(col, 0.35), bx, sy + 7 - bh, 1, bh);
      bx += bw;
    }
  }
}

function sky(c: Ctx, x: number, y: number, w: number, h: number): void {
  for (let j = 0; j < h; j++) {
    const k = j / Math.max(1, h - 1);
    c.fillStyle = mix(P.skyTop, P.skyBottom, k);
    c.fillRect(x, y + j, w, 1);
  }
}

function mix(a: string, b: string, k: number): string {
  const pa = parseInt(a.slice(1), 16), pb = parseInt(b.slice(1), 16);
  const ch = (s: number) => Math.round(((pa >> s) & 255) + (((pb >> s) & 255) - ((pa >> s) & 255)) * k);
  return `rgb(${ch(16)},${ch(8)},${ch(0)})`;
}

/** Whether a color is dark (night skies). */
function dark(hex: string): boolean {
  const n = parseInt(hex.slice(1), 16);
  return ((n >> 16) & 255) * 0.3 + ((n >> 8) & 255) * 0.59 + (n & 255) * 0.11 < 90;
}

function rnd(n: number): number {
  return ((Math.imul(n ^ 0x9e3779b9, 2654435761) >>> 0) % 1000) / 1000;
}

function windowPane(c: Ctx, x: number, y: number, w: number, h: number, t: number): void {
  obox(c, x, y, w, h, P.frame, { glint: false });
  const ix = x + 2, iy = y + 2, iw = w - 4, ih = h - 4;
  sky(c, ix, iy, iw, ih);
  const clip = (fn: () => void) => {
    c.save();
    c.beginPath();
    c.rect(ix, iy, iw, ih);
    c.clip();
    fn();
    c.restore();
  };
  clip(() => {
    switch (TH.view) {
      case "hills": {
        const cx = ix + ((Math.floor(t / 600) + x) % (iw - 6));
        px(c, "#ffffff", cx, iy + 4, 6, 2);
        px(c, "#ffffff", cx + 1, iy + 3, 3, 1);
        for (let i = 0; i < iw; i++) {
          const hh = 3 + Math.round(Math.sin((i + x) / 4) * 1.5 + Math.sin((i + x) / 9) * 1.5);
          px(c, P.ground, ix + i, iy + ih - hh, 1, hh);
          px(c, shade(P.ground, 0.3), ix + i, iy + ih - hh, 1, 1);
        }
        return;
      }
      case "sea": {
        px(c, "#fff1a8", ix + iw - 8, iy + 2, 4, 4);
        px(c, "#ffd84a", ix + iw - 7, iy + 3, 2, 2);
        const sea = Math.floor(ih * 0.45);
        px(c, P.ground, ix, iy + ih - sea, iw, sea);
        px(c, shade(P.ground, 0.3), ix, iy + ih - sea, iw, 1);
        for (let i = 0; i < 5; i++) {
          const wx = ix + ((Math.floor(t / 300) + i * 7 + x) % iw);
          px(c, shade(P.ground, 0.45), wx, iy + ih - sea + 2 + (i % 3) * 2, 3, 1);
        }
        if (TH.id === "gigantic") {
          // An iceberg waiting on the horizon.
          const bx = ix + iw - 12 - (x % 6);
          sprite(c, ["...W....", "..WWw...", ".WWWWw..", "WWWWWWw."], bx, iy + ih - sea - 4, { W: "#f2f8ff", w: "#b8d4ec" });
        }
        if (TH.id === "bahamas") {
          // A black-sailed ship.
          const sx = ix + ((Math.floor(t / 1200) + x) % iw);
          px(c, "#1a1a1e", sx + 2, iy + ih - sea - 7, 1, 7);
          px(c, "#1a1a1e", sx, iy + ih - sea - 6, 5, 4);
          px(c, "#5a3a22", sx - 1, iy + ih - sea - 1, 7, 2);
        }
        if (TH.id === "med") {
          // A white sail on the horizon.
          const sx = ix + ((Math.floor(t / 900) + x) % iw);
          px(c, "#ffffff", sx, iy + ih - sea - 4, 2, 4);
          px(c, "#5a3a22", sx - 1, iy + ih - sea, 4, 1);
        }
        return;
      }
      case "city": {
        const night = dark(P.skyTop);
        if (night) for (let i = 0; i < 6; i++) px(c, "#ffffff", ix + Math.floor(rnd(x + i) * iw), iy + Math.floor(rnd(x * 3 + i) * ih * 0.4), 1, 1);
        let bx = ix;
        let n = x;
        while (bx < ix + iw) {
          const bw = 4 + Math.floor(rnd(n) * 5);
          const bh = Math.floor(ih * (0.35 + rnd(n + 7) * 0.55));
          const body = night ? "#0e0b1e" : shade(P.ground, (rnd(n + 3) - 0.5) * 0.3);
          px(c, body, bx, iy + ih - bh, bw, bh);
          for (let wy = iy + ih - bh + 2; wy < iy + ih - 1; wy += 3) {
            for (let wx = bx + 1; wx < bx + bw - 1; wx += 2) {
              if (night) {
                const on = rnd(wx * 31 + wy * 7 + Math.floor(t / 2000)) > 0.55;
                if (on) px(c, ["#ff2bd6", "#00f0ff", "#ffd400"][Math.floor(rnd(wx + wy) * 3)]!, wx, wy, 1, 1);
              } else px(c, shade(body, 0.35), wx, wy, 1, 1);
            }
          }
          bx += bw + 1;
          n++;
        }
        return;
      }
      case "upside": {
        // A red, stormy world: dead trees and drifting specks; now and then a flash.
        if (Math.floor(t / 150) % 47 === 0) {
          c.globalAlpha = 0.35;
          px(c, "#ff6a5a", ix, iy, iw, ih);
          c.globalAlpha = 1;
        }
        px(c, P.ground, ix, iy + ih - 3, iw, 3);
        for (let k = 0; k < 2; k++) {
          const tx = ix + 4 + k * Math.floor(iw / 2) + (x % 5);
          px(c, "#14060a", tx, iy + ih - 12, 1, 10);
          px(c, "#14060a", tx - 2, iy + ih - 10, 2, 1);
          px(c, "#14060a", tx + 1, iy + ih - 8, 3, 1);
          px(c, "#14060a", tx - 3, iy + ih - 11, 1, 1);
          px(c, "#14060a", tx + 3, iy + ih - 9, 1, 1);
        }
        for (let i = 0; i < 8; i++) {
          const sx = ix + ((Math.floor(t / 400) + Math.floor(rnd(x + i) * iw)) % iw);
          const sy = iy + ((Math.floor(t / 700) + Math.floor(rnd(x + i * 7) * ih)) % ih);
          px(c, "rgba(255,220,220,0.7)", sx, sy, 1, 1);
        }
        return;
      }
      case "snow": {
        for (let i = 0; i < iw; i++) {
          const hh = 4 + Math.round(Math.sin((i + x) / 6) * 1.5);
          px(c, P.ground, ix + i, iy + ih - hh, 1, hh);
        }
        for (let k = 0; k < 4; k++) {
          const tx = ix + 3 + Math.floor(rnd(x + k * 5) * (iw - 6));
          sprite(c, ["..o..", ".ooo.", "ooooo", ".ooo.", "ooooo", "..o.."], tx, iy + ih - 10, { o: "#2f4a3a" });
        }
        for (let i = 0; i < 12; i++) {
          const sx = ix + ((Math.floor(rnd(x + i * 3) * iw) + Math.floor(t / 900)) % iw);
          const sy = iy + ((Math.floor(rnd(x + i * 11) * ih) + Math.floor(t / 250)) % ih);
          px(c, "#ffffff", sx, sy, 1, 1);
        }
        return;
      }
      case "factory": {
        px(c, P.ground, ix, iy + ih - 5, iw, 5);
        for (let k = 0; k < 3; k++) {
          const cx = ix + 3 + k * Math.floor(iw / 3) + (x % 4);
          const ch = 8 + ((k * 5 + x) % 5);
          px(c, "#5a3028", cx, iy + ih - 5 - ch, 3, ch);
          px(c, "#3a2018", cx - 1, iy + ih - 5 - ch, 5, 1);
          for (let s = 0; s < 3; s++) {
            const puff = (Math.floor(t / 500) + s * 3 + k) % 9;
            c.globalAlpha = 0.55 - puff * 0.05;
            px(c, "#cfcac0", cx - 1 + Math.floor(puff / 2), iy + ih - 7 - ch - puff, 3, 2);
          }
          c.globalAlpha = 1;
        }
        return;
      }
      case "code": {
        // Columns of green glyphs falling at their own speeds.
        for (let col = 0; col < iw; col += 2) {
          const speed = 120 + Math.floor(rnd(x + col) * 200);
          const head = (Math.floor(t / speed) + Math.floor(rnd(col * 7 + x) * 40)) % (ih + 12);
          for (let k = 0; k < 8; k++) {
            const yy = head - k * 2;
            if (yy < 0 || yy >= ih) continue;
            px(c, k === 0 ? "#d8ffe0" : `rgba(58,255,106,${(1 - k / 8).toFixed(2)})`, ix + col, iy + yy, 1, 1);
          }
        }
        return;
      }
      case "jungle": {
        // A smoking volcano, palms, and a long neck over the trees.
        px(c, "#6a5a4a", ix + iw - 14, iy + ih - 12, 10, 12);
        px(c, "#6a5a4a", ix + iw - 12, iy + ih - 14, 6, 2);
        c.globalAlpha = 0.5;
        px(c, "#d8d8d8", ix + iw - 11 + (Math.floor(t / 700) % 2), iy + ih - 17, 3, 2);
        c.globalAlpha = 1;
        const nx = ix + ((Math.floor(t / 500) + x) % (iw + 20)) - 10;
        sprite(c, ["....oo", "...o..", "...o..", "..o...", "oooo..", "oooo..", "o..o.."], nx, iy + ih - 13, { o: "#3a4a3a" });
        for (let i = 0; i < iw; i++) {
          const hh = 4 + Math.round(Math.sin((i + x) / 3) * 1.5 + rnd(i + x) * 1.5);
          px(c, P.ground, ix + i, iy + ih - hh, 1, hh);
          px(c, shade(P.ground, 0.25), ix + i, iy + ih - hh, 1, 1);
        }
        for (let k = 0; k < 2; k++) {
          const tx = ix + 4 + k * Math.floor(iw / 2) + (x % 3);
          px(c, "#6b4a2b", tx, iy + ih - 11, 1, 8);
          sprite(c, ["oo.oo", ".ooo.", "o.o.o"], tx - 2, iy + ih - 13, { o: "#2f7a3a" });
        }
        return;
      }
      case "pandora": {
        for (let i = 0; i < 10; i++) px(c, "#ffffff", ix + Math.floor(rnd(x + i * 13) * iw), iy + Math.floor(rnd(x + i * 29) * ih * 0.5), 1, 1);
        // Floating mountains, bobbing slowly, with vines hanging down.
        for (let k = 0; k < 2; k++) {
          const b = Math.round(Math.sin(t / 1400 + k * 2));
          const mx = ix + 3 + k * Math.floor(iw / 2) + (x % 4);
          const my = iy + 3 + k * 3 + b;
          px(c, "#3a5a4a", mx, my, 9, 3);
          px(c, "#2a4a3a", mx + 2, my + 3, 5, 2);
          px(c, "#3ad8a8", mx, my, 9, 1);
          px(c, "#1f6a4a", mx + 3, my + 5, 1, 3);
        }
        px(c, P.ground, ix, iy + ih - 4, iw, 4);
        for (let i = 0; i < 6; i++) {
          const gx = ix + Math.floor(rnd(x + i * 5) * iw);
          const on = (Math.floor(t / 500) + i) % 4 !== 0;
          px(c, on ? ["#3ad8c8", "#c88aff", "#4a8aff"][i % 3]! : "#1a4a4a", gx, iy + ih - 5 - (i % 3), 1, 2 + (i % 2));
        }
        return;
      }
      case "beach": {
        px(c, "#fff1a8", ix + iw - 8, iy + 2, 4, 4);
        const sea = Math.floor(ih * 0.4);
        px(c, P.ground, ix, iy + ih - sea, iw, sea - 4);
        px(c, shade(P.ground, 0.3), ix, iy + ih - sea, iw, 1);
        px(c, "#ecd8a0", ix, iy + ih - 4, iw, 4);
        // A striped umbrella on the sand.
        const ux = ix + 3 + (x % 5);
        sprite(c, [".RWRW.", "RWRWRW", "..o...", "..o..."], ux, iy + ih - 8, { R: "#e8503a", W: "#ffffff", o: "#5a3a22" });
        if (TH.id === "teeth") {
          // A fin that comes and goes.
          const fx = ix + ((Math.floor(t / 250) + x * 3) % (iw + 30)) - 15;
          sprite(c, ["..o", ".oo", "ooo"], fx, iy + ih - sea + 1, { o: "#4a5a6a" });
        }
        return;
      }
      case "stars": {
        for (let i = 0; i < 14; i++) {
          const sx = ix + Math.floor(rnd(x + i * 13) * iw), sy = iy + Math.floor(rnd(x + i * 29) * ih);
          const tw = (Math.floor(t / 300) + i) % 7 === 0;
          px(c, tw ? "#9fb4ff" : "#ffffff", sx, sy, 1, 1);
        }
        const pxx = ix + Math.floor(rnd(x) * (iw - 8)) + 1;
        px(c, "#e07a4a", pxx, iy + ih - 9, 6, 6);
        px(c, "#f0a070", pxx + 1, iy + ih - 9, 3, 2);
        px(c, "#ffd8a8", pxx - 2, iy + ih - 6, 10, 1);
        return;
      }
      case "wasteland": {
        let bx = ix;
        let n = x + 3;
        while (bx < ix + iw) {
          const bw = 3 + Math.floor(rnd(n) * 5);
          const bh = Math.floor(ih * (0.2 + rnd(n + 5) * 0.5));
          px(c, "#4a3424", bx, iy + ih - bh, bw, bh);
          // Broken tops.
          if (rnd(n + 9) > 0.4) px(c, P.skyBottom, bx + Math.floor(bw / 2), iy + ih - bh, Math.ceil(bw / 2), 2);
          bx += bw + 2;
          n++;
        }
        px(c, P.ground, ix, iy + ih - 2, iw, 2);
        for (let i = 0; i < 4; i++) px(c, "rgba(255,220,170,0.6)", ix + ((Math.floor(t / 120) + i * 9 + x) % iw), iy + 3 + i * 3, 1, 1);
        return;
      }
      case "castle": {
        const cx = ix + ((Math.floor(t / 700) + x) % (iw - 6));
        px(c, "#ffffff", cx, iy + 3, 5, 2);
        for (let i = 0; i < iw; i++) {
          const hh = 3 + Math.round(Math.sin((i + x) / 5) * 1.5);
          px(c, P.ground, ix + i, iy + ih - hh, 1, hh);
        }
        const kx = ix + Math.floor(iw / 2) - 5;
        const stone = "#8a8a9a";
        px(c, stone, kx, iy + ih - 9, 10, 6);
        px(c, stone, kx - 1, iy + ih - 12, 3, 9);
        px(c, stone, kx + 8, iy + ih - 12, 3, 9);
        for (let i = 0; i < 5; i++) px(c, stone, kx + i * 2, iy + ih - 10, 1, 1);
        px(c, "#3a3a4a", kx + 4, iy + ih - 6, 2, 3);
        px(c, "#5a5a5a", kx, iy + ih - 16, 1, 5);
        px(c, "#d43a3a", kx + 1, iy + ih - 16 + (Math.floor(t / 300) % 2), 3, 2);
        return;
      }
      case "desert": {
        px(c, "#fff1a8", ix + 3, iy + 3, 4, 4);
        px(c, shade(P.ground, -0.15), ix + iw - 14, iy + ih - 9, 9, 9);
        px(c, shade(P.ground, -0.15), ix + iw - 16, iy + ih - 9, 2, 1);
        px(c, P.ground, ix, iy + ih - 3, iw, 3);
        const k = ix + 6 + (x % 7);
        px(c, "#3f7a3a", k, iy + ih - 8, 2, 6);
        px(c, "#3f7a3a", k - 2, iy + ih - 6, 2, 1);
        px(c, "#3f7a3a", k - 2, iy + ih - 7, 1, 1);
        px(c, "#3f7a3a", k + 2, iy + ih - 5, 2, 1);
        px(c, "#3f7a3a", k + 3, iy + ih - 6, 1, 1);
        return;
      }
    }
  });
  if (!dark(P.skyTop)) px(c, INK, x + Math.floor(w / 2), y + 1, 1, h - 2);
  else px(c, P.frame, x + Math.floor(w / 2), y + 1, 1, h - 2);
}

/** The picture next to the clock, by theme. */
function picture(c: Ctx, x: number, y: number, t: number): void {
  switch (TH.decor) {
    case "heart":
      obox(c, x, y, 16, 12, P.frame, { glint: false });
      px(c, "#ffe3ee", x + 2, y + 2, 12, 8);
      sprite(c, [".oo.oo.", "oKKoKKo", "oKKKKKo", ".oKKKo.", "..oKo..", "...o..."], x + 4, y + 3, { o: INK, K: "#ff5fa2" });
      return;
    case "anchor":
      obox(c, x, y, 16, 12, P.frame, { glint: false });
      px(c, "#d7f0ff", x + 2, y + 2, 12, 8);
      sprite(c, ["..o..", ".o.o.", "..o..", "ooooo", "..o..", "o.o.o", ".ooo."], x + 6, y + 2, { o: "#1f5fa8" });
      return;
    case "neon": {
      const on = Math.floor(t / 1700) % 9 !== 0;
      c.globalAlpha = on ? 0.35 : 0.1;
      px(c, "#ff2bd6", x - 1, y - 1, 18, 14);
      c.globalAlpha = 1;
      sprite(c, ["...ooo..", "..oo....", ".oooooo.", "....oo..", "...oo...", "..o....."], x + 4, y + 3, { o: on ? "#ffd6f7" : "#6b2b5c" });
      return;
    }
    case "floppy":
      obox(c, x + 2, y, 12, 12, "#2f4f8f", { glint: false });
      px(c, "#d8d3cc", x + 5, y + 1, 6, 4);
      px(c, "#2f4f8f", x + 9, y + 2, 1, 2);
      px(c, "#ffffff", x + 4, y + 7, 8, 4);
      px(c, "#e0605a", x + 5, y + 8, 6, 1);
      return;
    case "sun":
      sprite(c, ["...oooo...", ".ooWWWWoo.", "oWWBBBBWWo", "oWBYYYYBWo", "oWBYYYYBWo", "oWWBBBBWWo", ".ooWWWWoo.", "...oooo..."], x + 3, y + 2, { o: INK, W: "#ffffff", B: "#2d6fb0", Y: "#ffd84a" });
      return;
    case "hazard":
      obox(c, x, y, 16, 12, "#e8b43a", { glint: false });
      for (let i = 0; i < 16; i += 4) px(c, "#2b2b2b", x + 1 + i, y + 1, 2, 1);
      sprite(c, ["...o...", "..oKo..", ".oKoKo.", ".oKKKo.", "ooooooo"], x + 4, y + 4, { o: "#2b2b2b", K: "#e8b43a" });
      return;
    case "banner":
      return; // Banners hang between the windows (see room()).
    case "none":
      return;
    case "peephole":
      // A gilded frame around nothing in particular.
      sprite(c, ["..YYYYYYYYYY..", ".YyYYyYYyYYyY.", "YY..........YY", "Yy..........yY", "YY..........YY", "Yy.....o....yY", "YY..........YY", "Yy..........yY", "YY..........YY", ".YyYYyYYyYYyY.", "..YYYYYYYYYY.."], x, y, { Y: "#e8c03a", y: "#b8902a", o: INK });
      return;
    case "award":
      sprite(c, ["oooooooo", "oYYYYYYo", ".oYYYYo.", "..oYYo..", "...oo...", "..oYYo..", ".oooooo."], x + 4, y + 2, { o: INK, Y: "#f0c840" });
      return;
    case "piggy": {
      // A glass piggy bank full of coins, hanging on a wire.
      const b = Math.round(Math.sin(t / 900));
      px(c, INK, x + 8, y - 6, 1, 6 + b);
      sprite(c, [".oooooooooo..", "oWWWWWWWWWWoo", "oWYYYWYYYYWWo", "oWYYYYYYYYWWo", "oWWYYYYYYWWo.", ".oooooooooo..", ".o.o....o.o.."], x + 2, y + b, { o: "#5a7a9a", W: "rgba(220,240,255,0.6)", Y: "#f0c840" });
      return;
    }
    case "money":
      for (let i = 0; i < 3; i++) {
        for (let j = 0; j < 3 - (i % 2); j++) {
          obox(c, x + i * 6, y + 8 - j * 3, 6, 4, "#6aa86a", { glint: false });
          px(c, "#d8f0d8", x + i * 6 + 2, y + 9 - j * 3, 2, 1);
        }
      }
      return;
    case "abstract":
      obox(c, x - 2, y - 1, 20, 14, P.frame, { glint: false });
      px(c, "#e86a3a", x, y + 1, 16, 5);
      px(c, "#a8302a", x, y + 6, 16, 2);
      px(c, "#3a2a2a", x, y + 8, 16, 3);
      return;
    case "pill":
      obox(c, x, y, 16, 12, "#1a1a1e", { glint: false });
      px(c, "#e83a3a", x + 3, y + 5, 4, 2);
      px(c, "#ff8a8a", x + 3, y + 5, 2, 1);
      px(c, "#3a6ae8", x + 9, y + 5, 4, 2);
      px(c, "#8aaaff", x + 9, y + 5, 2, 1);
      return;
    case "dino":
      obox(c, x, y, 16, 12, P.frame, { glint: false });
      px(c, "#e8d8a8", x + 2, y + 2, 12, 8);
      sprite(c, ["......ooo", ".....oooo", "....ooo..", "o..oooo..", ".ooooo...", "..o..o..."], x + 3, y + 3, { o: "#3a2a1a" });
      return;
    case "ring": {
      obox(c, x, y, 16, 12, "#3a2a1a", { glint: false });
      if (Math.floor(t / 600) % 2 === 0) {
        c.globalAlpha = 0.3;
        px(c, "#ffd84a", x + 4, y + 3, 8, 6);
        c.globalAlpha = 1;
      }
      sprite(c, [".ooo.", "o...o", "o...o", ".ooo."], x + 6, y + 4, { o: "#f0c840" });
      return;
    }
    case "jolly":
      px(c, "#5a3a22", x + 1, y - 2, 1, 15);
      px(c, "#1a1a1e", x + 2, y, 13, 9);
      sprite(c, [".ooo.", "ooooo", "o.o.o", ".ooo.", "o.o.o"], x + 6, y + 2, { o: "#f2f2f2" });
      return;
    case "briefcase": {
      const on = Math.floor(t / 900) % 3 !== 0;
      c.globalAlpha = on ? 0.4 : 0.15;
      px(c, "#ffd84a", x + 1, y + 1, 14, 6);
      c.globalAlpha = 1;
      obox(c, x + 2, y + 5, 12, 7, "#1a1a1e", { glint: false });
      px(c, "#ffd84a", x + 4, y + 6, 8, 1);
      px(c, "#8a8a8a", x + 7, y + 4, 2, 1);
      return;
    }
    case "shark":
      obox(c, x, y - 1, 16, 14, "#f2f2f2", { glint: false });
      px(c, "#2a6ab0", x + 2, y + 4, 12, 7);
      sprite(c, ["....o..", "...ooo.", "..ooooo", "oWoWoWo"], x + 5, y + 4, { o: "#4a5a6a", W: "#ffffff" });
      px(c, "#c8302a", x + 3, y + 1, 10, 2);
      return;
    case "ghost":
      sprite(c, ["...RRRRRR...", ".RR......RR.", "RR..WWW.R.RR", "R..WoWoR...R", "R..WWWR....R", "R..WWR.W...R", "R..WR.WW...R", "RR.RWWW...RR", ".RR......RR.", "...RRRRRR..."], x + 2, y + 1, { R: "#d8302a", W: "#ffffff", o: INK });
      return;
    case "bolt":
      obox(c, x, y, 16, 12, P.frame, { glint: false });
      px(c, "#1a1a3a", x + 2, y + 2, 12, 8);
      sprite(c, ["...oo", "..oo.", ".oooo", "...o.", "..o..", ".o..."], x + 5, y + 3, { o: Math.floor(t / 250) % 6 === 0 ? "#ffffff" : "#ffd84a" });
      return;
    case "maze":
      obox(c, x, y, 16, 12, P.frame, { glint: false });
      px(c, "#2f5a2a", x + 2, y + 2, 12, 8);
      sprite(c, ["WWWWW.WWWWWW", "W....W.....W", "W.WWWW.WWW.W", "W.W......W.W", "W.W.WWWW.W.W", "W...W......W", "WWWWWWWWW.WW"], x + 2, y + 2, { W: "#e8eef5" });
      return;
    case "alien":
      obox(c, x, y - 1, 16, 14, "#1a1a1e", { glint: false });
      sprite(c, ["..oooo..", ".oGGGGo.", "oGooGooG", "oGooGooG", ".oGGGGo.", "..oGGo..", "...oo..."], x + 4, y + 2, { o: "#0a0a0a", G: "#7ad84a" });
      return;
    case "katana":
      px(c, "#3a2a1e", x + 1, y + 9, 14, 2);
      px(c, "#3a2a1e", x + 2, y + 4, 1, 6);
      px(c, "#3a2a1e", x + 13, y + 4, 1, 6);
      px(c, "#e8eef5", x + 3, y + 4, 10, 1);
      px(c, "#ffffff", x + 4, y + 4, 4, 1);
      px(c, "#e8c96a", x + 12, y + 3, 1, 3);
      px(c, "#1a1a1e", x + 13, y + 4, 3, 1);
      return;
    case "cake":
      obox(c, x + 1, y + 3, 14, 9, "#f5c8d6", { glint: false });
      px(c, "#7ab8e8", x + 7, y + 4, 2, 7);
      px(c, "#7ab8e8", x + 2, y + 6, 12, 1);
      sprite(c, ["o.o", ".o."], x + 6, y + 1, { o: "#7ab8e8" });
      return;
    case "egg": {
      const open = Math.floor(t / 2200) % 5 === 0;
      sprite(c, open ? ["o.o.o.o.", "oGGGGGGo", "oGEEEEGo", "oGEEEEGo", "oGGGGGGo", ".oooooo."] : ["..oooo..", ".oGGGGo.", "oGEGGEGo", "oGGEEGGo", "oGEGGEGo", ".oooooo."], x + 4, y + 4, { o: "#1a2a1a", G: "#6a7a5a", E: "#4a5a3a" });
      return;
    }
    case "robot":
      obox(c, x, y - 1, 16, 14, "#1a1a1e", { glint: false });
      sprite(c, [".oooooo.", "oMMMMMMo", "oMRMMRMo", "oMMMMMMo", ".oMMMMo.", ".oMoMoMo", "..oooo.."], x + 4, y + 2, { o: "#0a0a0a", M: "#c3c9d4", R: Math.floor(t / 500) % 2 ? "#ff2a2a" : "#a81a1a" });
      return;
    case "pan":
      for (let i = 0; i < 3; i++) {
        px(c, INK, x + 3 + i * 5, y - 1, 1, 3);
        sprite(c, [".ooo.", "oCCCo", "oCcCo", ".ooo.", "..o.."], x + 1 + i * 5, y + 2 + (i % 2), { o: "#5a3a1a", C: "#c8703a", c: "#e8a05a" });
      }
      return;
    case "rose":
      sprite(c, ["..oRo...", ".oRRRo..", ".oRrRo..", "..oRo...", "...G..GG", "..GG.G..", "....G...", "....G..."], x + 4, y + 2, { o: "#6a1a1a", R: "#c8202a", r: "#e84a4a", G: "#3a6a2a" });
      return;
    case "planet":
      obox(c, x, y, 16, 12, P.frame, { glint: false });
      px(c, "#05060f", x + 2, y + 2, 12, 8);
      px(c, "#9b8cff", x + 6, y + 4, 4, 4);
      px(c, "#ffd8a8", x + 4, y + 6, 8, 1);
      px(c, "#ffffff", x + 3, y + 3, 1, 1);
      px(c, "#ffffff", x + 12, y + 8, 1, 1);
      return;
    case "wanted":
      obox(c, x, y - 1, 16, 14, "#e8d8b0", { glint: false });
      px(c, "#5a3a22", x + 3, y + 1, 10, 1);
      sprite(c, [".ooo.", "osssO", "osesO", ".oso.", "ooooo"], x + 5, y + 3, { o: "#5a3a22", s: "#d8c090", e: "#5a3a22", O: "#5a3a22" });
      px(c, "#5a3a22", x + 3, y + 10, 10, 1);
      return;
    default:
      obox(c, x, y, 16, 12, "#8a5a32", { glint: false });
      px(c, "#a8d8f0", x + 2, y + 2, 12, 8);
      sprite(c, ["....o.......", "...oWo..o...", "..oMMMooMo..", ".oMMMMMMMMo."], x + 2, y + 5, { o: "#5b4a3a", W: "#ffffff", M: "#7a6a5a" });
      px(c, "#5fae5a", x + 2, y + 9, 12, 1);
      px(c, "#ffd34d", x + 11, y + 3, 2, 2);
  }
}

function banner(c: Ctx, x: number, y: number, color: string): void {
  px(c, "#5e3b20", x - 1, y, 12, 1);
  sprite(c, ["oooooooooo", "oBBBBBBBBo", "oBBBBBBBBo", "oBBBYYBBBo", "oBBYYYYBBo", "oBBBYYBBBo", "oBBBBBBBBo", "oBBBBBBBBo", "oBBBBBBBBo", ".oBBBBBBo.", "..oBBBBo..", "...oooo..."], x, y + 1, { o: INK, B: color, Y: "#d4a93a" });
}

function torch(c: Ctx, x: number, y: number, t: number): void {
  px(c, INK, x, y + 6, 3, 6);
  px(c, "#6b4a2b", x + 1, y + 6, 1, 6);
  const f = Math.floor((t + x * 50) / 120) % 3;
  px(c, "#ff9a2a", x, y + 2 + (f === 1 ? 1 : 0), 3, 4);
  px(c, "#ffe08a", x + 1, y + 3 + f % 2, 1, 2);
  c.globalAlpha = 0.12;
  px(c, "#ffb04a", x - 5, y - 2, 13, 14);
  c.globalAlpha = 1;
}

function clock(c: Ctx, x: number, y: number): void {
  sprite(c, [".ooooo.", "oCCCCCo", "oCCCCCo", "oCCCCCo", "oCCCCCo", "oCCCCCo", ".ooooo."], x, y, { o: INK, C: CREAM });
  const d = new Date();
  const ha = ((d.getHours() % 12) / 12) * Math.PI * 2, ma = (d.getMinutes() / 60) * Math.PI * 2;
  px(c, INK, x + 3, y + 3);
  px(c, INK, x + 3 + Math.round(Math.sin(ha)), y + 3 - Math.round(Math.cos(ha)));
  px(c, "#e0632f", x + 3 + Math.round(Math.sin(ma) * 2), y + 3 - Math.round(Math.cos(ma) * 2));
}

// ---------- layout ----------

export interface Hit { id: string; kind: "member" | "visitor"; x: number; y: number; w: number; h: number }
export interface Label { text: string; x: number; y: number; maxW: number; sub?: { text: string; color: string } }
export interface DrawResult { hits: Hit[]; labels: Label[] }

const WALL_H = 34;

const HEAD_H = 26;
const EMPTY_H = 24;

/** A stretch of the office floor with its own sign: a room, or the common area. */
interface Zone {
  key: string; label: string; empty: string; members: MemberView[];
  headY: number; y: number; end: number;
  /** Left edge of the first desk, and how many desks stand side by side. */
  x: number; cols: number;
  /** A room the person opened: a box of its own with four walls, a door and a carpet in `tint`. */
  room: boolean; tint: string;
  /** A locked room: its door is shut and its sign carries a padlock. */
  locked: boolean;
  /** Whether the room has a wall of its own behind it; the first row leans on the building's wall. */
  back: boolean;
  /** The manager's corner: its first desk, with the job board in the place beside it. */
  corner?: boolean;
  /** Places the person chose for desks here, and where each member's desk ended up, in `members` order. */
  pins?: Record<string, Spot>;
  spots?: Spot[];
  /** On a drawn map: where the doorway is (null: none) and where a guest stands. */
  door?: [number, number] | null;
  guest?: [number, number];
  /** Members of this zone who have no floor to put a desk on. */
  homeless?: Set<string>;
}

/** How many desk places a zone takes, and which one the person at `i` sits in. */
const places = (z: Zone) => z.members.length + (z.corner ? 1 : 0);
const placeOf = (z: Zone, i: number) => (z.corner && i > 0 ? i + 1 : i);

/** Carpet colours for rooms, in the order the rooms were opened. */
const CARPETS = ["#4f7cff", "#3cc49a", "#e8b43a", "#e0605a", "#b45cd6", "#2fb5c9"];
/** The carpet colour of the room at this place in the list; the side panel marks the room with it. */
export function roomTint(index: number): string {
  return CARPETS[index % CARPETS.length]!;
}
/** An empty room is still tall enough to stand in. */
const ROOM_EMPTY_H = 44;
/** Under a row of rooms: its front wall, then a strip of corridor. */
const ROOM_GAP = 18;
const DOOR_X = 18;
const DOOR_W = 16;
interface Layout { w: number; h: number; officeW: number; cols: number; breakX: number; zones: Zone[]; end: number }

export interface RoomInfo { id: string; name: string; locked?: boolean }
/** One trip into another room, ready to be shown: who went, where, and what they looked for. */
export interface Trek {
  at: string; from?: string; room: string; text: string; reading: boolean;
  /** A question put to the colleague `to`. `id` ties its two lines; the second one is `done` and carries the answer. */
  ask?: boolean; to?: string; id?: string; done?: boolean; failed?: boolean;
}

let rooms: RoomInfo[] = [];

/** The rooms the person opened. Without any, everyone works on the one open floor. */
export function setRooms(list: RoomInfo[]): void {
  rooms = list;
}

function roomIdOf(m: MemberView, known: RoomInfo[]): string | undefined {
  const r = (m as unknown as { room?: string }).room;
  return r && known.some((x) => x.id === r) ? r : undefined;
}

/**
 * The areas of the floor, top to bottom: one walled room for each room the person opened, then the common
 * area, the open floor for everyone who sits in no room. Only a room the person opened ever gets walls. The
 * crew's manager is in the common area too, at a desk in its corner.
 */
function zoneList(members: MemberView[], known: RoomInfo[], live = false): Zone[] {
  const words = ZONE_WORDS[lang];
  const staffFirst = (list: MemberView[]) => [...list.filter((m) => m.profile), ...list.filter((m) => !m.profile)];
  const z = (key: string, label: string, empty: string, list: MemberView[], tint = "", locked = false): Zone => ({ key, label, empty, members: list, headY: 0, y: 0, end: 0, x: 6, cols: 1, room: !!tint, tint, locked, back: false });
  const lead = live ? members.find(isLeadMember) : undefined;
  const rest = lead ? members.filter((m) => m !== lead) : members;
  const open = staffFirst(rest.filter((m) => !roomIdOf(m, known)));
  const common = z("common", words.common, words.nobody, lead ? [lead, ...open] : open);
  common.corner = !!lead;
  if (live) common.pins = floorPlan?.desks;
  return [
    ...known.map((r, i) => z(`room:${r.id}`, r.name.toLocaleUpperCase(lang).slice(0, 18), words.emptyRoom, staffFirst(rest.filter((m) => roomIdOf(m, known) === r.id)), roomTint(i), !!r.locked)),
    common,
  ];
}

/** How wide the floor for desks is, and the places in the manager's corner no other desk may take. */
const deskWidth = (officeW: number) => officeW - 12;
const cornerSpots = (z: Zone): Spot[] => (z.corner ? [{ x: 0, y: 0 }, ...(z.cols > 1 ? [{ x: CELL_W, y: 0 }] : [])] : []);

let floorPlan: Floor | undefined;

/** The floor the person arranged; without one the desks stand in rows. */
export function setFloor(f: Floor | undefined): void {
  // While editing, the draft on screen is the truth; what arrives from outside waits for Save or Cancel.
  if (!editing) floorPlan = clean(f);
}
function clean(f: Floor | undefined): Floor | undefined {
  if (f?.version !== 1 || !f.desks || typeof f.desks !== "object") return;
  return f.map && !valid(f.map) ? { ...f, map: undefined } : f;
}

let editing: { saved: Floor | undefined } | undefined;
/** Whether the borders of the areas are shown as lines that can be pulled. */
let handles = false;
export function showHandles(on: boolean): void {
  handles = on;
}
let preview: [[number, number], [number, number]] | undefined;
export function setPreview(p: typeof preview): void {
  preview = p;
}
/** Starts a draft, drawing the map from what is on screen if the person never drew one. */
export function editStart(): boolean {
  if (!drawn) return false;
  editing = { saved: floorPlan };
  floorPlan = { ...floorPlan, version: 1, desks: { ...floorPlan?.desks }, map: floorPlan?.map ?? toMap(drawn) };
  return true;
}
export function editFloor(next?: Floor): Floor | undefined {
  if (next) floorPlan = next;
  return floorPlan;
}
/** Ends the draft. What was saved comes back; a Save arrives the usual way, through `setFloor`. */
export function editStop(): void {
  if (editing) floorPlan = editing.saved;
  editing = undefined;
}

/** The last real office drawn, for picking things up. */
let drawn: Layout | undefined;
let dragging: { key: string; from: Spot; dx: number; dy: number } | undefined;

/** A piece of furniture or wall decor on screen, with how far it may be moved from its own place. */
interface Placed { key: string; x: number; y: number; w: number; h: number; min: Spot; max: Spot }
let pieces: Placed[] = [];
/** Set while the real office is drawn: only there do the person's places apply. */
let arranging: { w: number; h: number } | undefined;
const within = (v: number, lo: number, hi: number) => Math.min(Math.max(lo, hi), Math.max(lo, v));

let wallTop = 0;

/** Paints one piece where the person put it, and says how far that is from (x, y). A wall piece stays on the wall. */
function piece(c: Ctx, key: string, x: number, y: number, w: number, h: number, paint: () => void, onWall = false): [number, number] {
  if (!arranging) {
    paint();
    return [0, 0];
  }
  if (floorPlan?.map?.hidden.includes(key)) return [-9999, -9999];
  // A wall piece belongs to the strip of wall it was hung on.
  const strip = floorPlan?.map ? wallTop : 0;
  const min = { x: -x, y: (onWall ? strip : WALL_H - 12) - y };
  const max = { x: arranging.w - w - x, y: (onWall ? strip + WALL_H : arranging.h) - h - y };
  const saved = floorPlan?.items?.[key];
  const held = dragging?.key === key ? dragging : undefined;
  const dx = within((held ? held.from.x + held.dx : saved?.x) || 0, min.x, max.x);
  const dy = within((held ? held.from.y + held.dy : saved?.y) || 0, min.y, max.y);
  pieces.push({ key, x: x + dx, y: y + dy, w, h, min, max });
  c.save();
  c.translate(dx, dy);
  paint();
  c.restore();
  return [dx, dy];
}

const inside = (x: number, y: number, rx: number, ry: number, w: number, h: number) => x >= rx && x < rx + w && y >= ry && y < ry + h;

/** The desk at these scene pixels, unless it is the manager's. */
function deskUnder(x: number, y: number): { z: Zone; id: string; spot: Spot } | undefined {
  for (const z of drawn?.zones ?? []) {
    const i = z.spots?.findIndex((s, i) => !(z.corner && i === 0) && !z.homeless?.has(z.members[i]!.id) && inside(x, y, z.x + s.x, z.y + s.y, CELL_W, 64)) ?? -1;
    if (i >= 0) return { z, id: z.members[i]!.id, spot: z.spots![i]! };
  }
  return;
}
const zoneOf = (id: string) => drawn?.zones.find((z) => z.members.some((m) => m.id === id));

export const pieceAt = (x: number, y: number): string | undefined => [...pieces].reverse().find((p) => inside(x, y, p.x, p.y, p.w, p.h))?.key;

/** What can be picked up at these scene pixels: a desk or a piece. */
export function grab(x: number, y: number): string | undefined {
  const d = deskUnder(x, y);
  return d ? `desk:${d.id}` : pieceAt(x, y);
}

/** The held thing follows the pointer, this far from where it was picked up. */
export function drag(key: string, dx: number, dy: number): void {
  const id = key.startsWith("desk:") ? key.slice(5) : undefined;
  const z = id ? zoneOf(id) : undefined;
  const from = dragging?.key === key ? dragging.from
    : id ? z?.spots?.[z.members.findIndex((m) => m.id === id)]
    : (floorPlan?.items?.[key] ?? { x: 0, y: 0 });
  if (from) dragging = { key, from, dx, dy };
}

/** Puts the held thing back where it was. */
export function cancelDrag(): void {
  dragging = undefined;
}

/** A change of seat the last drop asks for: the member was put down in another room, or in the common area. */
let seatAsked: { id: string; room?: string } | undefined;
export function takeSeat(): typeof seatAsked {
  const s = seatAsked;
  seatAsked = undefined;
  return s;
}

/** Lets it go. Returns the floor to keep, or nothing when it cannot stand there. */
export function drop(): Floor | undefined {
  const held = dragging;
  dragging = undefined;
  if (!held || !drawn) return;
  const base: Floor = { ...floorPlan, version: 1, desks: { ...floorPlan?.desks } };
  if (!held.key.startsWith("desk:")) {
    const p = pieces.find((p) => p.key === held.key);
    if (!p) return;
    const at = { x: within(held.from.x + held.dx, p.min.x, p.max.x), y: within(held.from.y + held.dy, p.min.y, p.max.y) };
    return (floorPlan = { ...base, items: { ...base.items, [held.key]: at } });
  }
  const id = held.key.slice(5);
  const z = zoneOf(id);
  if (!z?.spots) return;
  const to = { x: held.from.x + held.dx, y: held.from.y + held.dy };
  if (!base.map) {
    // Is the desk put down inside a room, or out of one? Rooms need a drawn map for that.
    const cx = z.x + to.x + CELL_W / 2, cy = z.y + to.y + CELL_H / 2;
    const target = drawn.zones.find((o) => o.room && inside(cx, cy, o.x - 2, o.headY, o.cols * CELL_W + 4, o.end + 3 - o.headY));
    if (!z.room && !target) {
      const at = Object.fromEntries(z.members.map((m, i) => [m.id, z.spots![i]!]));
      const lead = z.corner ? z.members[0]?.id : undefined;
      if (lead) delete at[lead];
      const next = moveDesk(at, id, to, deskWidth(drawn.officeW), cornerSpots(z));
      // Desks of people who are elsewhere for now keep their place.
      return next ? (floorPlan = { ...base, desks: { ...base.desks, ...next } }) : undefined;
    }
  }
  const map = base.map ?? toMap(drawn);
  return dropOnMap(base, map, id, { x: z.x + held.dx + z.spots[z.members.findIndex((m) => m.id === id)]!.x, y: z.y - WALL_H + held.dy + z.spots[z.members.findIndex((m) => m.id === id)]!.y });
}

function dropOnMap(base: Floor, map: FloorMap, id: string, to: Spot): Floor | undefined {
  // Every desk on screen keeps its place, so none moves on its own.
  const at: Record<string, Spot> = {};
  for (const z of drawn!.zones) z.members.forEach((m, i) => { if (!z.homeless?.has(m.id)) at[m.id] = { x: z.x + z.spots![i]!.x, y: z.y - WALL_H + z.spots![i]!.y }; });
  const from = at[id];
  const snap = (v: number) => Math.max(0, Math.round(v / 8) * 8);
  const drop = from ? { x: from.x + Math.round((to.x - from.x) / 8) * 8, y: from.y + Math.round((to.y - from.y) / 8) * 8 } : { x: snap(to.x), y: snap(to.y) };
  const area = areaAt(map, drop.x + CELL_W / 2, drop.y + 40);
  const was = zoneOf(id)!.key;
  const room = map.rooms[area];
  const zoneKey = room ? `room:${room}` : area === COMMON ? "common" : undefined;
  if (!zoneKey) return;
  const hit = Object.keys(at).filter((o) => o !== id && overlaps(at[o]!, drop));
  if (zoneKey !== was && room && (hit.length || !fits(map, area, drop))) {
    // Put down anywhere in another room is enough: they get a free place there, and a small room grows one.
    const used = Object.keys(at).filter((o) => o !== id).map((o) => at[o]!);
    let spot = placeInArea(map, [""], area, [...used])[0];
    if (!spot) {
      map = makeRoom(map, area);
      spot = placeInArea(map, [""], area, [...used])[0];
    }
    if (!spot) return;
    at[id] = spot;
  } else if (!fits(map, area, drop)) return;
  else if (hit.length) {
    // Two desks of the same room change places; anything else keeps them where they are.
    const other = at[hit[0]!]!;
    if (hit.length > 1 || zoneKey !== was || !from || Math.abs(other.x - drop.x) >= CELL_W / 2 || Math.abs(other.y - drop.y) >= CELL_H / 2) return;
    at[hit[0]!] = from;
    at[id] = other;
  } else at[id] = drop;
  if (zoneKey !== was) seatAsked = { id, room };
  return (floorPlan = { ...base, map: { ...map, desks: { ...map.desks, ...at } } });
}

/** Turns the desk at these scene pixels: lying, upright facing right, upright facing left. */
export function turnDesk(x: number, y: number): Floor | undefined {
  for (const z of drawn?.zones ?? []) {
    const i = z.spots ? z.spots.findIndex((s) => inside(x, y, z.x + s.x, z.y + s.y, CELL_W, 64)) : -1;
    const id = z.members[i]?.id;
    if (!id) continue;
    const turns = { ...floorPlan?.turns };
    const next = ((turns[id] ?? 0) + 1) % 3;
    if (next === 1 || next === 2) turns[id] = next;
    else delete turns[id];
    return (floorPlan = { ...floorPlan, version: 1, desks: { ...floorPlan?.desks }, turns });
  }
}

function layout(w: number, h: number, zones: Zone[] = []): Layout {
  // Stepped, not proportional: the break room keeps its size while the window is dragged.
  const breakW = w < 380 ? 104 : w < 520 ? 136 : 170;
  const officeW = w - breakW;
  const cols = Math.max(1, Math.floor((officeW - 12) / CELL_W));
  let at = WALL_H + 5;
  for (let i = 0; i < zones.length; ) {
    const zn = zones[i]!;
    if (!zn.room) {
      zn.x = 6;
      zn.cols = cols;
      zn.headY = at;
      zn.y = at + HEAD_H;
      // The manager's desk never moves: it is the first place of its corner.
      const ids = zn.members.slice(zn.corner ? 1 : 0).map((m) => m.id);
      const spots = placeDesks(ids, cols, deskWidth(officeW), zn.pins ?? {}, cornerSpots(zn));
      zn.spots = zn.corner ? [{ x: 0, y: 0 }, ...spots] : spots;
      zn.end = zn.y + (zn.spots.length ? Math.max(...zn.spots.map((s) => s.y)) + CELL_H : EMPTY_H);
      at = zn.end + 6;
      i++;
      continue;
    }
    // Rooms stand side by side for as long as they fit, each as wide as its people need.
    const row: Zone[] = [];
    let used = 0;
    while (i < zones.length && zones[i]!.room) {
      const r = zones[i]!;
      // One desk more than its people, so a room never looks cramped and a guest has a place to stand.
      const want = Math.min(cols, Math.max(r.members.length + 1, 2, Math.ceil((textWidth(r.label) + 24) / CELL_W)));
      if (row.length && used + want > cols) break;
      r.cols = want;
      r.x = 6 + used * CELL_W;
      used += want;
      row.push(r);
      i++;
    }
    const tall = Math.max(...row.map((r) => (r.members.length ? Math.ceil(r.members.length / r.cols) * CELL_H : ROOM_EMPTY_H)));
    for (const r of row) {
      r.spots = r.members.map((_, i) => ({ x: (i % r.cols) * CELL_W, y: Math.floor(i / r.cols) * CELL_H }));
      r.back = at > WALL_H + 5;
      r.headY = at;
      r.y = at + HEAD_H;
      r.end = r.y + tall;
    }
    at = row[0]!.end + ROOM_GAP;
  }
  return { w, h, officeW, breakX: officeW, cols, zones, end: zones.length ? zones[zones.length - 1]!.end : at };
}

let lang: "tr" | "en" = "en";

/** Localised words painted in the scene. */
export function setSceneLanguage(l: "tr" | "en"): void {
  lang = l;
}

let companyName = "";

/** The name on the wall sign. Empty hides the sign. */
export function setCompanyName(name: string): void {
  companyName = name.trim();
}

/** Splits a name into at most two lines that each fit `max` pixels. Whole words are kept: when the name is
 * too long the last words are left off and the end gets a dot; only a single huge word is cut. */
function signLines(name: string, max: number): string[] {
  const words = name.split(/\s+/).filter(Boolean);
  const w = (s: string): number => textWidth(s);
  const split = (ws: string[], dot: string): string[] | null => {
    if (w(ws.join(" ") + dot) <= max) return [ws.join(" ") + dot];
    let best: string[] | null = null;
    let bestW = Infinity;
    for (let i = 1; i < ws.length; i++) {
      const a = ws.slice(0, i).join(" "), b = ws.slice(i).join(" ") + dot;
      const m = Math.max(w(a), w(b));
      if (m <= max && m < bestW) {
        bestW = m;
        best = [a, b];
      }
    }
    return best;
  };
  for (let k = words.length; k >= 1; k--) {
    const r = split(words.slice(0, k), k < words.length ? "." : "");
    if (r) return r;
  }
  // Even the first word alone is too wide: cut it.
  let out = words[0] ?? "";
  while (out.length > 1 && w(out + ".") > max) out = out.slice(0, -1);
  return [out + (out === words[0] ? "" : ".")];
}

/** The company's own sign, hung on the wall between the first two windows in the theme's sign colours. */
function companySign(c: Ctx, L: Pick<Layout, "officeW">, windows: number[], ww: number, hang = piece): void {
  if (!companyName || !windows.length) return;
  const x0 = windows[0]! + ww + 2;
  const x1 = (windows[ww > 34 ? 2 : 1] ?? L.officeW - 50) - 2;
  const room = x1 - x0;
  if (room < 24) return;
  const lines = signLines(companyName, room - 8);
  const tw = Math.max(...lines.map((l) => textWidth(l)));
  const w = tw + 8;
  const h = lines.length === 2 ? 19 : 13;
  const x = x0 + Math.floor((room - w) / 2);
  const y = lines.length === 2 ? 4 : 6;
  hang(c, "company", x, y, w, h, () => {
    // Two short hooks it hangs from.
    px(c, INK, x + 3, y - 3, 1, 3);
    px(c, INK, x + w - 4, y - 3, 1, 3);
    obox(c, x, y, w, h, P.sign, { glint: false });
    lines.forEach((l, i) => text(c, l, x + 4 + Math.floor((tw - textWidth(l)) / 2), y + 4 + i * 7, P.signText));
  }, true);
}

/** Floors and walls the person can pick, over the theme's own look. */
export const FLOORS: Record<string, { kind: Theme["floor"]; a: string; b: string; seam: string }> = {
  parquet: { kind: "planks", a: "#c99662", b: "#bd8a57", seam: "#8d613a" },
  ceramic: { kind: "terracotta", a: "#eae7df", b: "#e2ded4", seam: "#b9b3a6" },
  carpet: { kind: "carpet", a: "#66769a", b: "#7687ab", seam: "#4d5a78" },
  checker: { kind: "tiles", a: "#eeeae0", b: "#4c4b58", seam: "#333333" },
  concrete: { kind: "concrete", a: "#b9b8b3", b: "#a9a8a2", seam: "#8c8b86" },
};
export const WALLS: Record<string, { kind: Theme["wall"] | "glass"; color: string }> = {
  paint: { kind: "plaster", color: "#e8e3d6" },
  white: { kind: "panels", color: "#f4f4f0" },
  brick: { kind: "brick", color: "#b26a50" },
  wood: { kind: "wood", color: "#ab7a4e" },
  glass: { kind: "glass", color: "#cfe6f5" },
};

/** Paints with a floor or wall the person picked, or with the theme's. */
function floorAs(c: Ctx, id: string | undefined, x0: number, x1: number, y0: number, y1: number): void {
  const f = id ? FLOORS[id] : undefined;
  if (!f) return floor(c, x0, x1, y0, y1);
  const keep = P;
  P = { ...P, floorA: f.a, floorB: f.b, seam: f.seam };
  floor(c, x0, x1, y0, y1, f.kind);
  P = keep;
}
function wallAs(c: Ctx, id: string | undefined, L: Layout): void {
  const w = id ? WALLS[id] : undefined;
  if (!w) return wall(c, L);
  if (w.kind === "glass") {
    // A glass front: sky behind thin frames, from the ceiling to the skirting.
    sky(c, 0, 0, L.w, WALL_H - 2);
    for (let x = 0; x < L.w; x += 24) px(c, "#5a6a7a", x, 0, 2, WALL_H - 2);
    px(c, "rgba(255,255,255,0.35)", 0, 8, L.w, 1);
    px(c, "#5a6a7a", 0, 0, L.w, 2);
    px(c, INK, 0, WALL_H - 2, L.w, 2);
    return;
  }
  const keep = P;
  P = { ...P, wall: w.color, wallDark: shade(w.color, -0.09) };
  wall(c, L, w.kind);
  P = keep;
}

function wall(c: Ctx, L: Layout, kind: Theme["wall"] = TH.wall): void {
  const top = WALL_H - 8;
  px(c, P.wall, 0, 0, L.w, WALL_H);
  const d = P.wallDark;
  switch (kind) {
    case "stripes":
      for (let x = 0; x < L.w; x += 6) px(c, d, x, 0, 1, top);
      break;
    case "hearts":
      for (let y = 3, r = 0; y < top - 3; y += 9, r++) {
        for (let x = (r % 2) * 6 + 2; x < L.w; x += 12) sprite(c, ["o.o", "ooo", ".o."], x, y, { o: d });
      }
      break;
    case "brick":
    case "stone": {
      const bw = kind === "stone" ? 12 : 8, bh = kind === "stone" ? 7 : 4;
      for (let y = 0, r = 0; y < top; y += bh, r++) {
        px(c, d, 0, y, L.w, 1);
        for (let x = (r % 2) * Math.floor(bw / 2); x < L.w; x += bw) {
          px(c, d, x, y, 1, bh);
          if (kind === "stone" && rnd(x * 7 + y) > 0.6) px(c, shade(P.wall, 0.08), x + 2, y + 2, bw - 4, bh - 3);
        }
      }
      break;
    }
    case "panels":
      for (let x = 0; x < L.w; x += 20) {
        px(c, d, x, 0, 1, top);
        px(c, shade(P.wall, 0.12), x + 1, 0, 1, top);
        px(c, d, x + 3, 3, 1, 1);
        px(c, d, x + 16, 3, 1, 1);
        px(c, d, x + 3, top - 4, 1, 1);
        px(c, d, x + 16, top - 4, 1, 1);
      }
      px(c, d, 0, Math.floor(top / 2), L.w, 1);
      break;
    case "plaster":
      for (let i = 0; i < L.w / 3; i++) px(c, d, Math.floor(rnd(i) * L.w), Math.floor(rnd(i + 999) * top), 1, 1);
      break;
    case "wood":
      for (let x = 0; x < L.w; x += 7) {
        px(c, d, x, 0, 1, top);
        if (rnd(x) > 0.7) px(c, shade(P.wall, -0.15), x + 3, Math.floor(rnd(x + 5) * (top - 3)), 2, 1);
      }
      break;
    case "pastel": {
      // Stair-step blocks in candy colors.
      const cols = [P.wall, P.wallDark, "#f5d76e"];
      for (let y = 0, r = 0; y < top; y += 6, r++) {
        for (let x = 0, k = 0; x < L.w; x += 8, k++) {
          px(c, cols[(Math.floor((k + r) / 2) + r) % 3]!, x, y, 8, 6);
          if ((k + r) % 2 === 0) px(c, shade(cols[(Math.floor((k + r) / 2) + r) % 3]!, -0.15), x, y + 5, 8, 1);
        }
      }
      break;
    }
    case "clouds":
      for (let y = 3, r = 0; y < top - 4; y += 9, r++) {
        for (let x = (r % 2) * 14 + 3; x < L.w; x += 28) sprite(c, ["..oo....", ".oooo.o.", "oooooooo"], x, y, { o: d });
      }
      break;
    case "code":
      for (let x = 1; x < L.w; x += 3) {
        for (let y = Math.floor(rnd(x) * 6); y < top; y += 2 + Math.floor(rnd(x + y) * 3)) {
          if (rnd(x * 13 + y) > 0.45) px(c, rnd(x + y * 7) > 0.85 ? "#7aff9a" : d, x, y, 1, 1);
        }
      }
      break;
    case "cracked":
      for (let i = 0; i < L.w / 4; i++) px(c, d, Math.floor(rnd(i) * L.w), Math.floor(rnd(i + 77) * top), 2, 1);
      for (let k = 0; k < L.w / 60; k++) {
        let cx = Math.floor(rnd(k * 11) * L.w), cy = 1;
        for (let s = 0; s < 10 && cy < top; s++) {
          px(c, shade(P.wall, -0.35), cx, cy, 1, 2);
          cx += rnd(k * 31 + s) > 0.5 ? 1 : -1;
          cy += 2;
        }
      }
      // Rust stains under the windows.
      for (let k = 0; k < L.w / 90; k++) px(c, "rgba(122,74,42,0.35)", Math.floor(rnd(k + 5) * L.w), top - 6, 3, 6);
      break;
  }
  px(c, P.trim, 0, top, L.w, 6);
  px(c, shade(P.trim, 0.3), 0, top, L.w, 1);
  px(c, INK, 0, WALL_H - 2, L.w, 2);
  if (TH.glow) {
    px(c, shade(P.trim, 0.5), 0, top + 2, L.w, 1);
    c.globalAlpha = 0.25;
    px(c, P.trim, 0, top - 3, L.w, 3);
    c.globalAlpha = 1;
  }
}

function floor(c: Ctx, x0: number, x1: number, y0: number, y1: number, kind: Theme["floor"] = TH.floor): void {
  const w = x1 - x0;
  switch (kind) {
    case "planks":
      for (let y = y0, row = 0; y < y1; y += 7, row++) {
        px(c, row % 2 ? P.floorA : P.floorB, x0, y, w, 7);
        px(c, P.seam, x0, y + 6, w, 1);
        for (let x = (row * 41) % 70; x < w; x += 70) px(c, P.seam, x0 + x, y, 1, 6);
        for (let x = ((row * 23) % 53) + 9; x < w; x += 53) px(c, shade(P.floorA, 0.15), x0 + x, y + 2, 3, 1);
      }
      return;
    case "carpet":
      px(c, P.floorA, x0, y0, w, y1 - y0);
      for (let y = y0 + 1; y < y1; y += 4) for (let x = ((y >> 2) % 2) * 2; x < w; x += 4) px(c, P.floorB, x0 + x, y, 1, 1);
      return;
    case "tiles":
      for (let y = y0; y < y1; y += 8) for (let x = 0; x < w; x += 8) px(c, ((x + y - y0) / 8) % 2 ? P.floorA : P.floorB, x0 + x, y, 8, 8);
      return;
    case "stone":
      for (let y = y0, r = 0; y < y1; y += 8, r++) {
        for (let x = -((r % 2) * 6); x < w; x += 12) {
          px(c, rnd(x * 13 + y) > 0.5 ? P.floorA : P.floorB, x0 + x, y, 12, 8);
          px(c, P.seam, x0 + x, y, 1, 8);
        }
        px(c, P.seam, x0, y, w, 1);
      }
      return;
    case "metal":
      for (let y = y0; y < y1; y += 16) {
        for (let x = 0; x < w; x += 16) {
          px(c, ((x + y - y0) / 16) % 2 ? P.floorA : P.floorB, x0 + x, y, 16, 16);
          px(c, P.seam, x0 + x, y, 16, 1);
          px(c, P.seam, x0 + x, y, 1, 16);
          px(c, shade(P.floorA, 0.25), x0 + x + 2, y + 2, 1, 1);
          px(c, shade(P.floorA, 0.25), x0 + x + 13, y + 13, 1, 1);
        }
      }
      return;
    case "terracotta":
      for (let y = y0; y < y1; y += 10) {
        for (let x = 0; x < w; x += 10) {
          px(c, rnd(x * 3 + y * 5) > 0.5 ? P.floorA : P.floorB, x0 + x, y, 10, 10);
          px(c, P.seam, x0 + x, y, 10, 1);
          px(c, P.seam, x0 + x, y, 1, 10);
        }
      }
      return;
    case "hex": {
      // Interlocking hexagons, like an old hotel carpet.
      px(c, P.floorA, x0, y0, w, y1 - y0);
      const tile = ["..oooo..", ".o.SS.o.", "o.S..S.o", "o.S..S.o", ".o.SS.o.", "..oooo..", "...oo...", "...oo..."];
      for (let y = y0, r = 0; y < y1; y += 8, r++) {
        for (let x = (r % 2) * 4 - 4; x < w; x += 8) sprite(c, tile, x0 + x, y, { o: P.floorB, S: P.seam });
      }
      return;
    }
    case "concrete":
      px(c, P.floorA, x0, y0, w, y1 - y0);
      for (let i = 0; i < (w * (y1 - y0)) / 40; i++) px(c, P.floorB, x0 + Math.floor(rnd(i) * w), y0 + Math.floor(rnd(i + 3333) * (y1 - y0)), 2, 1);
      for (let k = 0; k < w / 50; k++) {
        let cx = x0 + Math.floor(rnd(k * 17) * w), cy = y0 + Math.floor(rnd(k * 19) * (y1 - y0));
        for (let s = 0; s < 14; s++) {
          px(c, P.seam, cx, cy, 2, 1);
          cx += 2;
          cy += rnd(k * 23 + s) > 0.5 ? 1 : -1;
        }
      }
      return;
  }
}

function room(c: Ctx, L: Layout, t: number): void {
  floor(c, 0, L.officeW, WALL_H, L.h);
  for (let y = WALL_H; y < L.h; y += 8) {
    for (let x = L.breakX; x < L.w; x += 8) px(c, ((x - L.breakX) / 8 + (y - WALL_H) / 8) % 2 ? P.breakA : P.breakB, x, y, 8, 8);
  }
  wall(c, L);
  px(c, INK, L.breakX - 1, WALL_H, 2, L.h - WALL_H - 46);
  px(c, shade(P.wall, -0.1), L.breakX, WALL_H, 1, L.h - WALL_H - 46);

  wallDecor(c, L, t);
}

/** What hangs on a stretch of wall whose top is at 0; the caller moves it where the stretch is. */
function wallDecor(c: Ctx, L: Pick<Layout, "w" | "officeW" | "breakX">, t: number, hang = piece): void {
  const windows: number[] = [];
  const style = arranging ? floorPlan?.map?.windows : undefined;
  const ww = style === "wide" ? 62 : style === "glass" ? 78 : 34;
  for (let x = 16; x + 34 < L.officeW - 50; x += 84) {
    const hh = style === "glass" ? 26 : 20, wy = style === "glass" ? 1 : 4;
    // Wide windows leave their second place to the company sign.
    if (!TH.noWindows && style !== "none" && !(companyName && ww > 34 && windows.length === 1)) hang(c, `window:${windows.length}`, x, wy, ww, hh, () => windowPane(c, x, wy, ww, hh, t), true);
    windows.push(x);
  }
  if (TH.lights) {
    // A sagging string of bulbs; each blinks on its own beat.
    const bulbs = ["#ff3a3a", "#ffd23a", "#3aff6a", "#3a8aff", "#ff6ad8"];
    for (let x = 2; x < L.w - 2; x++) px(c, "#2b2b2b", x, 2 + Math.round(Math.abs(Math.sin(x / 9)) * 3), 1, 1);
    for (let x = 5, i = 0; x < L.w - 4; x += 9, i++) {
      const yy = 3 + Math.round(Math.abs(Math.sin(x / 9)) * 3);
      const on = (Math.floor(t / 400) + i * 7) % 5 !== 0;
      const col = bulbs[i % bulbs.length]!;
      px(c, on ? col : shade(col, -0.6), x, yy, 2, 3);
      if (on) {
        c.globalAlpha = 0.25;
        px(c, col, x - 2, yy - 1, 6, 5);
        c.globalAlpha = 1;
      }
    }
  }
  if (TH.decor === "banner") windows.forEach((x, i) => { if (i < windows.length - 1 || windows.length === 1) banner(c, x + 46, 4, TH.shirts[i % TH.shirts.length]!); });
  if (TH.torches) windows.forEach((x) => torch(c, x - 8, 6, t));
  hang(c, "clock", L.officeW - 46, 8, 7, 7, () => clock(c, L.officeW - 46, 8), true);
  hang(c, "picture", L.officeW - 31, 4, 18, 14, () => (TH.decor !== "banner" ? picture(c, L.officeW - 30, 6, t) : banner(c, L.officeW - 30, 4, "#1f3f7a")), true);
  hang(c, "shelf", L.w - 34, 2, 28, 30, () => shelf(c, L.w - 34, 2, 28, 30, 7), true);
  const [a, b] = TH.sign[lang];
  const room = L.w - L.breakX - 44;
  // Both words when they fit, else the first one.
  const label = b && textWidth(`${a} ${b}`) + 8 <= room ? `${a} ${b}` : a;
  const sw = Math.min(room, textWidth(label) + 8);
  hang(c, "sign", L.breakX + 8, 6, Math.max(sw, 30), 13, () => {
    obox(c, L.breakX + 8, 6, Math.max(sw, 30), 13, P.sign, { glint: false });
    text(c, label, L.breakX + 12, 10, P.signText);
  }, true);
  companySign(c, L, windows, ww, hang);
}

function barCounter(c: Ctx, x0: number): void {
  // Drawn against a wall that ends at WALL_H; `breakRoom` moves it where its area starts.
  obox(c, x0, WALL_H - 2, 30, 12, shade(P.table, -0.1));
  switch (TH.bar) {
    case "coffee":
      obox(c, x0 + 3, WALL_H - 14, 11, 14, "#5a5f73");
      px(c, "#ff5a5a", x0 + 5, WALL_H - 11, 2, 1);
      px(c, "#2b2b38", x0 + 6, WALL_H - 6, 4, 3);
      break;
    case "barrel":
      sprite(c, [".ooooooooo.", "oBBBBBBBBBo", "obbbbbbbbbo", "oBBBBBBBBBo", "oBBBBBBBBBo", "obbbbbbbbbo", "oBBBBBBBBBo", "oBBBBBBBBBo", "obbbbbbbbbo", "oBBBBBBBBBo", ".ooooooooo."], x0 + 3, WALL_H - 13, { o: INK, B: P.barrel ?? "#8a5a2a", b: "#4a4a52" });
      px(c, "#c9a03a", x0 + 13, WALL_H - 7, 2, 1);
      break;
    case "cooler":
      sprite(c, ["..ooooo..", ".oWWWWWo.", ".oWwWWWo.", ".oWWWWWo.", "..ooooo..", ".ooooooo.", ".oSSSSSo.", ".oSRSBSo.", ".oSSSSSo.", ".oSSSSSo.", ".ooooooo."], x0 + 3, WALL_H - 14, { o: INK, W: "#8fd0ff", w: "#e0f4ff", S: "#e6ebf2", R: "#e05a4a", B: "#4a8ae0" });
      break;
  }
  sprite(c, ["oooo.", "oMMoo", "oBBo.", ".oo.."], x0 + 18, WALL_H - 5, { o: INK, M: P.mug, B: P.mugBand });
}

function breakRoom(c: Ctx, L: Pick<Layout, "w" | "h" | "breakX">, top = WALL_H): [number, number][] {
  const x0 = L.breakX + 6;
  piece(c, "bar", x0, top - 16, 30, 26, () => {
    c.save();
    c.translate(0, top - WALL_H);
    barCounter(c, x0);
    c.restore();
  });
  const cw = Math.min(66, L.w - x0 - 10);
  const cy = top + 30;
  const seats: [number, number][] = [];
  for (let s = x0 + 6; s < x0 + cw - 8 && seats.length < 4; s += 15) seats.push([s, cy - 16]);
  const [sofaX, sofaY] = piece(c, "couch", x0, cy - 12, cw + 5, 17, () => obox(c, x0 + 2, cy - 12, cw, 10, shade(P.couch, -0.08)));
  // sleepers sit between the backrest and the seat, so the seat is drawn after them (see draw()).
  couchFront = () => {
    c.save();
    c.translate(sofaX, sofaY);
    obox(c, x0 + 2, cy - 4, cw, 9, P.couch);
    for (let s = x0 + 8; s < x0 + cw - 6; s += 15) px(c, P.cushion, s, cy - 3, 11, 1);
    obox(c, x0, cy - 8, 5, 13, shade(P.couch, -0.15));
    obox(c, x0 + cw, cy - 8, 5, 13, shade(P.couch, -0.15));
    c.restore();
  };
  piece(c, "rug", x0 + 6, cy + 14, Math.min(54, cw - 6), 18, () => {
    obox(c, x0 + 6, cy + 14, Math.min(54, cw - 6), 18, P.rug, { glint: false });
    px(c, P.rugLine, x0 + 10, cy + 18, Math.min(46, cw - 14), 1);
    px(c, P.rugLine, x0 + 10, cy + 27, Math.min(46, cw - 14), 1);
  });
  // The couch's own places move with it.
  for (const s of seats) {
    s[0] += sofaX;
    s[1] += sofaY;
  }
  [L.w - 18, L.breakX + 4].forEach((px0, i) => piece(c, `plant:${i}`, px0, L.h - 18, 14, 14, () => plant(c, px0, L.h - 18)));
  for (let y = cy + 40; y < L.h - 30; y += 30) {
    for (let x = x0 + 4; x < L.w - 22; x += 22) seats.push([x, y - 2]);
  }
  return seats;
}

let couchFront: () => void = () => undefined;

/** Visitors drawn last frame, and the ones now walking out (their chat has closed). */
let lobbyPrev = new Map<string, [number, number]>();
const leavers: { x: number; y: number; since: number }[] = [];
const LEAVE_MS = 1100;

function lobby(c: Ctx, L: Pick<Layout, "h" | "officeW">, x0 = 0): [number, number][] {
  const y = L.h - 10;
  obox(c, x0 + 14, y - 2, 32, 9, P.sign, { glint: false });
  text(c, "HI", x0 + 26, y + 1, P.signText);
  const spots: [number, number][] = [];
  for (let x = x0 + 54; x < L.officeW - 24 && spots.length < 6; x += 20) spots.push([x, L.h - 26]);
  return spots;
}

/** Name plate: yellow with a star for staff (agents), plain cream for freelancers. */
function plate(c: Ctx, cx: number, y: number, name: string, presence: Presence, staff = false): void {
  const label = name.toLocaleUpperCase().slice(0, 12);
  const w = textWidth(label) + (staff ? 16 : 10);
  const x = Math.round(cx - w / 2);
  obox(c, x, y, w, 11, staff ? "#ffcc33" : CREAM, { glint: false });
  if (staff) sprite(c, [".#.", "###", ".#."], x + w - 6, y + 4, { "#": INK });
  const dot = STATE[presence];
  px(c, dot, x + 2, y + 3, 3, 5);
  px(c, shade(dot, -0.3), x + 2, y + 7, 3, 1);
  text(c, label, x + 7, y + 3, INK);
}

// ---------- agent characters and tools ----------

/** Small signs for agent characters, 8 × 8, shown on the desk and in the side panel. */
const SIGNS: Record<string, { rows: string[]; map: Record<string, string> }> = {
  cloud: { rows: ["..oooo..", ".oWWWWo.", "oWWWWWWo", "oWWWWWWo", ".oooooo.", ".B..B...", "...B..B.", ".B......"], map: { o: "#5a6070", W: "#aab2c0", B: "#4a8ae0" } },
  hardhat: { rows: ["........", "...oo...", "..oYYo..", ".oYYYYo.", ".oYYYYo.", "oYYYYYYo", "oooooooo", "........"], map: { o: INK, Y: "#f0c030" } },
  shield: { rows: ["oooooooo", "oBBBWBBo", "oBBBWBBo", "oWWWWWWo", "oBBBWBBo", ".oBBWBo.", "..oBBo..", "...oo..."], map: { o: INK, B: "#3a6ad0", W: "#e8eef5" } },
  magnifier: { rows: ["..oooo..", ".oGGGGo.", "oGWGGGGo", "oGGGGGGo", ".oGGGGo.", "..ooooo.", "......oo", ".......o"], map: { o: INK, G: "#a8d8f0", W: "#ffffff" } },
  eye: { rows: ["........", "..oooo..", ".oWWWWo.", "oWWBBWWo", "oWWBBWWo", ".oWWWWo.", "..oooo..", "........"], map: { o: INK, W: "#ffffff", B: "#3a6a9a" } },
  question: { rows: [".oooooo.", "oYYYYYYo", "oYoooYYo", "ooo.oYYo", "...oYYo.", "...oYo..", "....o...", "...oYo.."], map: { o: INK, Y: "#f0c030" } },
  bolt: { rows: ["....ooo.", "...oYYo.", "..oYYo..", ".oYYYYYo", "..ooYYo.", "...oYo..", "...oo...", "..o....."], map: { o: INK, Y: "#ffd84a" } },
  scissors: { rows: ["oo....oo", "oWo..oWo", ".oWooWo.", "..oWWo..", "..oRRo..", ".oRo.oRo", "oRo..oRo", ".oo...oo"], map: { o: INK, W: "#d8dde4", R: "#e05a4a" } },
  ruler: { rows: ["........", "oooooooo", "oYoYoYYo", "oYoYoYYo", "oYYYYYYo", "oooooooo", "........", "........"], map: { o: INK, Y: "#e8c060" } },
  flask: { rows: ["..oooo..", "...oo...", "...oo...", "..oGGo..", ".oGGGGo.", "oGGGGGGo", "oGGGGGGo", ".oooooo."], map: { o: INK, G: "#6ad08a" } },
  book: { rows: [".oooooo.", "oRRRRRWo", "oRRRRRWo", "oRYYRRWo", "oRRRRRWo", "oRRRRRWo", "oRRRRRWo", ".oooooo."], map: { o: INK, R: "#3a6ab0", W: "#f2ecd8", Y: "#f0c840" } },
  flame: { rows: ["...o....", "..oRo...", "..oRRo..", ".oRRYRo.", ".oRYYRo.", "oRYYYYRo", "oRYYYYRo", ".oooooo."], map: { o: INK, R: "#e8503a", Y: "#ffd84a" } },
  horns: { rows: ["o......o", "oR....Ro", "oRo..oRo", ".oRooRo.", ".oRRRRo.", "oRWRRWRo", ".oRRRRo.", "..oooo.."], map: { o: INK, R: "#d03a3a", W: "#ffd84a" } },
  sun: { rows: ["o..o..o.", ".o.o.o..", "..oYYo..", "ooYYYYoo", "..oYYo..", ".o.o.o..", "o..o..o.", "........"], map: { o: "#e8a020", Y: "#ffd84a" } },
  bulb: { rows: ["..oooo..", ".oYYYYo.", "oYYWYYYo", "oYYYYYYo", ".oYYYYo.", "..oGGo..", "..oGGo..", "...oo..."], map: { o: INK, Y: "#ffe070", W: "#ffffff", G: "#9aa0aa" } },
  cap: { rows: ["........", "...oo...", ".ooBBoo.", "oBBBBBBo", ".ooBBooY", "..oBBo.Y", "..oooo.Y", "........"], map: { o: INK, B: "#2b2b38", Y: "#f0c030" } },
  notebook: { rows: ["oooooo..", "oWWWWo..", "oWooWo..", "oWWWWo.o", "oWooWooY", "oWWWWoY.", "ooooooo.", "........"], map: { o: INK, W: "#f2ecd8", Y: "#f0c030" } },
  broom: { rows: [".....oo.", "....oBo.", "...oBo..", "..oBo...", ".oYYYo..", "oYYYYo..", "oYoYoYo.", "........"], map: { o: INK, B: "#8a5a32", Y: "#e8c060" } },
  coin: { rows: ["..oooo..", ".oYYYYo.", "oYYooYYo", "oYoYYYYo", "oYoYYYYo", "oYYooYYo", ".oYYYYo.", "..oooo.."], map: { o: "#8a6a1a", Y: "#f0c840" } },
  heart: { rows: ["........", ".oo..oo.", "oRRooRRo", "oRWRRRRo", "oRRRRRRo", ".oRRRRo.", "..oRRo..", "...oo..."], map: { o: INK, R: "#e8506a", W: "#ffffff" } },
  stopwatch: { rows: ["...oo...", "..oooo..", ".oWWWWo.", "oWWoWWWo", "oWWooWWo", "oWWWWWWo", ".oWWWWo.", "..oooo.."], map: { o: INK, W: "#f2f2f2" } },
  rocket: { rows: ["...oo...", "..oWWo..", "..oWBo..", "..oWWo..", ".ooWWoo.", "oRoWWoRo", "o..YY..o", "...YY..."], map: { o: INK, W: "#e8eef5", B: "#4a8ae0", R: "#e05a4a", Y: "#ffb030" } },
  fist: { rows: ["........", ".oooooo.", "oSoSoSoo", "oSoSoSSo", "oSSSSSSo", "oSSSSSSo", ".oSSSSo.", "..oooo.."], map: { o: INK, S: "#e8b894" } },
};

/** Draws a character sign at (x, y). */
function sign(c: Ctx, id: string, x: number, y: number): void {
  const s = SIGNS[id];
  if (s) sprite(c, s.rows, x, y, s.map);
}

const signUrls = new Map<string, string>();

/** A character sign as an image URL, for the side panel. */
export function signIcon(id: string): string {
  const hit = signUrls.get(id);
  if (hit) return hit;
  const off = document.createElement("canvas");
  off.width = 8;
  off.height = 8;
  sign(off.getContext("2d")!, id, 0, 0);
  const url = off.toDataURL();
  signUrls.set(id, url);
  return url;
}

let traitSigns: Record<string, string> = {};
let toolNames: Record<string, string> = {};

/** Which sign each character has, and each tool's name; both come from the app. */
export function setAgentInfo(signs: Record<string, string>, names: Record<string, string>): void {
  traitSigns = signs;
  toolNames = names;
}

/** A steady color per AI tool family, so the same tool always looks the same. */
export function toolColor(launcherId: string): string {
  const fam: Record<string, string> = {
    claude: "#d9774a", "claude-app": "#d9774a",
    codex: "#2f9a7a", "chatgpt-app": "#2f9a7a",
    agy: "#4a7ae0", "antigravity-app": "#4a7ae0", gemini: "#4a7ae0",
    kimi: "#8a5ae0", "kimi-app": "#8a5ae0",
    "zcode-app": "#2f6fd0",
    copilot: "#6a6a7a", ollama: "#5a5a5a",
    qwen: "#6a4ae0", opencode: "#2a8a9a", goose: "#c98a2a", amp: "#e0504a", "cursor-agent": "#3a3a4a", cursor: "#3a3a4a", aider: "#3aa05a", crush: "#d04a9a", devin: "#2f6f5e", comatecli: "#2a5ae0", minimax: "#e0407a", mimo: "#ff6900", muse: "#2a6ae0", windsurf: "#1aa88a", openclaw: "#d03a3a", hermes: "#7a5ae0", grok: "#2a2a2a",
  };
  return fam[launcherId] ?? "#7a7a8a";
}

export function toolName(launcherId: string): string {
  return toolNames[launcherId] ?? launcherId;
}

/** A yellow staff card on a lanyard, drawn on a 14-wide person whose sprite starts at (x, y). */
function badge(c: Ctx, x: number, y: number): void {
  px(c, "#e0632f", x + 5, y + 9, 1, 2);
  px(c, "#e0632f", x + 8, y + 9, 1, 2);
  px(c, INK, x + 5, y + 11, 4, 4);
  px(c, "#ffcc33", x + 6, y + 12, 2, 2);
}

/** A small helper the tool started for this member (a sub-agent), hopping beside the desk. */
function helper(c: Ctx, x: number, y: number, t: number): void {
  const b = Math.floor(t / 300) % 2;
  sprite(c, [".ooo.", "osSso", ".ooo.", "oCCCo", "oCCCo", ".o.o."], x, y - b, { o: INK, s: "#f6d5b8", S: "#e8c4a4", C: "#9fd6c9" });
}

/** A desk standing upright: seen from its end, the person beside it, the screen edge-on across from them. */
function sideDesk(c: Ctx, x: number, y: number, staff: boolean, look: Look, pres: Presence, turn: 1 | 2, t: number): void {
  // Drawn facing right; facing left is the same picture mirrored across the cell.
  const at = (dx: number, w: number) => (turn === 1 ? x + dx : x + CELL_W - dx - w);
  const top = staff ? P.desk : P.table;
  obox(c, at(12, 12), y + 24, 12, 5, shade(P.table, -0.3), { glint: false });
  if (staff) sprite(c, CHAIR, at(12, 14), y + 17, { o: INK, C: P.chair, H: shade(P.chair, 0.35), D: shade(P.chair, -0.25) });
  const seated = pres === "working" || pres === "done";
  if (seated) person(c, at(13, 14), y + 17, look, { seated: true, type: pres === "working" ? Math.floor(t / 150) : undefined });
  if (pres === "waiting") person(c, at(8, 14), y + 9, look, { wave: Math.floor(t / 350) % 2 === 0 });
  if (staff && pres !== "off") badge(c, at(pres === "waiting" ? 8 : 13, 14), seated ? y + 17 : y + 9);
  px(c, "rgba(43,30,30,0.25)", at(27, 20), y + 46, 20, 3);
  obox(c, at(27, 20), y + 9, 20, 30, top);
  obox(c, at(27, 20), y + 38, 20, 9, staff ? P.deskFront : shade(P.table, -0.2), { glint: false });
  obox(c, at(40, 5), y + 13, 5, 18, P.bezel, { glint: false });
  px(c, screenColor(pres), at(39, 2), y + 15, 2, 14);
  obox(c, at(30, 5), y + 17, 5, 12, P.keyboard, { glint: false });
}

function deskCell(c: Ctx, x: number, y: number, m: MemberView, look: Look, selected: boolean, t: number, away = false, asked?: "working" | "done"): void {
  // Someone who walked off to another room has left the chair empty until they are back. Someone a colleague
  // came to with a question is at the desk working on it, whatever they were doing before.
  const pres = away ? "off" : (asked ?? m.activity.presence);
  if (selected) {
    const col = Math.floor(t / 400) % 2 ? STATE.select : shade(STATE.select, -0.2);
    px(c, col, x + 1, y, CELL_W - 2, 2);
    px(c, col, x + 1, y + 62, CELL_W - 2, 2);
    px(c, col, x + 1, y, 2, 64);
    px(c, col, x + CELL_W - 3, y, 2, 64);
  }
  const staff = !!m.profile;
  const turn = floorPlan?.turns?.[m.id];
  if (arranging && turn) sideDesk(c, x, y, staff, look, pres, turn, t);
  else {
  if (staff) {
    if (TH.throne) {
      // A crown of blades behind the chair.
      for (let i = 0; i < 7; i++) {
        const bx = x + 25 + i * 2, h = 4 + ((i * 3) % 4);
        px(c, INK, bx, y + 13 - h, 2, h + 1);
        px(c, "#c3c9d4", bx, y + 13 - h + 1, 1, h);
      }
    }
    sprite(c, CHAIR, x + 25, y + 13, { o: INK, C: P.chair, H: shade(P.chair, 0.35), D: shade(P.chair, -0.25) });
  }
  else obox(c, x + 26, y + 20, 12, 5, shade(P.table, -0.3), { glint: false });
  const seated = pres === "working" || pres === "done";
  // Finished: still at the desk, hands off the keyboard.
  if (seated) person(c, x + 25, y + 13, look, { seated: true, type: pres === "working" ? Math.floor(t / 150) : undefined });
  if (pres === "waiting") person(c, x + 25, y + 5, look, { wave: Math.floor(t / 350) % 2 === 0 });
  // Agents wear a staff card; drawn before the desk so the desk hides what a seated person's lap would.
  if (staff && pres !== "off") badge(c, x + 25, seated ? y + 13 : y + 5);
  px(c, "rgba(43,30,30,0.25)", x + 5, y + 46, 56, 3);
  if (staff) {
    obox(c, x + 3, y + 26, 58, 8, P.desk);
    obox(c, x + 3, y + 33, 58, 12, P.deskFront, { glint: false });
    obox(c, x + 43, y + 35, 15, 8, shade(P.deskFront, 0.12), { glint: false });
    px(c, "#f0c75e", x + 50, y + 38, 2, 1);
    px(c, INK, x + 6, y + 45, 3, 3);
    px(c, INK, x + 55, y + 45, 3, 3);
    staffDevice(c, x, y, pres, t);
    if (TH.device !== "book" && TH.device !== "typewriter") sprite(c, ["oooo.", "oMMoo", "oBBoo", "oooo."], x + 48, y + 22, { o: INK, M: P.mug, B: P.mugBand });
  } else {
    obox(c, x + 6, y + 27, 52, 6, P.table);
    px(c, INK, x + 9, y + 33, 2, 12);
    px(c, INK, x + 53, y + 33, 2, 12);
    freeDevice(c, x, y, pres, t);
  }
  }
  if (pres === "working") bubble(c, x + 32, y - 1, "…", t);
  if (pres === "waiting" && !m.limit) bubble(c, x + 32, y - 8, "!", t);
  if (pres === "done" && !m.limit) bubble(c, x + 32, y - 1, "check", t);
  if (m.limit) bubble(c, x + 32, y - 8, "battery", t);
  for (let i = 0; i < Math.min(m.helpers, 2); i++) helper(c, x + 2 + i * 9, y + 30, t + i * 200);
  // An agent's character signs float over the right end of the desk.
  const traits = staff ? (m.profile?.persona?.traits ?? []) : [];
  traits.forEach((id, i) => {
    const s = traitSigns[id];
    if (s) sign(c, s, x + 52 - i * 9, y + 6 + (Math.floor((t + i * 500) / 700) % 2));
  });
  plate(c, x + 32, y + 50, m.name, asked ?? m.activity.presence, staff);
}

// ---------- loading scene ----------

const BUBBLE = [
  ".oooooooooo.",
  "oBBBBBBBBBBo",
  "oBlllllllBBo",
  "oBBBBBBBBBBo",
  "oBllllBBBBBo",
  "oBBBBBBBBBBo",
  ".oooooooooo.",
  "..oo........",
  "...o........",
];
const LENS = [
  ".oooo...",
  "oWwWWo..",
  "oWWWWo..",
  "oWWWWo..",
  ".ooooh..",
  ".....hh.",
  "......hh",
  ".......h",
];
export const LOADING_W = 160;
export const LOADING_H = 78;
const LOOP_MS = 6400;

/** The waiting screen: a small detective checks one chat bubble after another with a magnifying glass. */
export function drawLoading(c: Ctx, t: number): void {
  c.clearRect(0, 0, LOADING_W, LOADING_H);
  obox(c, 1, 1, LOADING_W - 2, LOADING_H - 2, "#fff1c9", { glint: false });
  const n = 6, gap = 22, x0 = 17, shelfY = 33;
  const p = (t % LOOP_MS) / LOOP_MS;
  const cur = Math.min(n - 1, Math.floor(p * n));
  // Shelf with the conversations on it.
  px(c, INK, 8, shelfY + 11, LOADING_W - 16, 2);
  px(c, "#b9824f", 8, shelfY + 13, LOADING_W - 16, 3);
  px(c, "#8a5a2a", 8, shelfY + 16, LOADING_W - 16, 1);
  for (let i = 0; i < n; i++) {
    const done = i < cur;
    const now = i === cur;
    const lift = now ? -(Math.floor(t / 180) % 2) : 0;
    const body = done ? "#9fe3c4" : now ? "#ffe27a" : "#e6dcbc";
    sprite(c, BUBBLE, x0 + i * gap - 6, shelfY + lift, { o: INK, B: body, l: shade(body, -0.22) });
    if (done) {
      const cx = x0 + i * gap - 2, cy = shelfY + 3;
      px(c, "#1f7a5a", cx, cy + 2, 1, 1);
      px(c, "#1f7a5a", cx + 1, cy + 3, 1, 1);
      px(c, "#1f7a5a", cx + 2, cy + 2, 1, 1);
      px(c, "#1f7a5a", cx + 3, cy + 1, 1, 1);
      px(c, "#1f7a5a", cx + 4, cy, 1, 1);
    }
  }
  // The detective walks along the floor in step with the check.
  const target = x0 + cur * gap + Math.sin(t / 260) * 1.2;
  const px0 = Math.round(target - 7);
  const look = lookFor("loading-detective", false);
  person(c, px0, 10, look, { bob: Math.floor(t / 200) % 2 });
  const sway = Math.round(Math.sin(t / 220) * 1);
  sprite(c, LENS, px0 + 10, 14 + sway, { o: INK, W: "rgba(190,230,255,0.9)", w: "#ffffff", h: "#8a5a2a" });
  // Indeterminate progress bar: stripes march to the right.
  const bx = 14, by = 63, bw = LOADING_W - 28;
  obox(c, bx - 1, by - 1, bw + 2, 9, "#fffbe6", { glint: false });
  for (let x = 0; x < bw - 2; x++) {
    const on = Math.floor((x + t / 28) / 6) % 2 === 0;
    px(c, on ? "#ffcc33" : "#f0a91c", bx + 1 + x, by + 1, 1, 5);
  }
}

/** Scene height needed to show these members' desks at scene width `w`. */
export function sceneHeight(w: number, members: MemberView[]): number {
  // 46 = the lobby row (visitors and the HI sign) under the last desk's name tags.
  const m = floorPlan?.map;
  if (m) return m.rows * T + WALL_H + (editing ? 8 * T : 0);
  return layout(w, 0, zoneList(members, rooms, true)).end + 46;
}

const ZONE_WORDS = {
  en: { common: "COMMON AREA", emptyRoom: "EMPTY ROOM", nobody: "NOBODY HERE", lead: "MANAGER", task: "Task" },
  tr: { common: "ORTAK ALAN", emptyRoom: "BOŞ ODA", nobody: "KİMSE YOK", lead: "YÖNETİCİ", task: "Görev" },
};

/** The carpet of the manager's office. */
const LEAD_TINT = "#8c3a55";
const isLeadMember = (m: MemberView) => !!(m as unknown as { lead?: boolean }).lead;

/** The manager's corner of the common area: a carpet, its sign and the job board, with no walls, so it
 * reads as part of the open floor. */
function managerCorner(c: Ctx, z: Zone, signW: number): void {
  const wide = z.cols > 1 ? 2 : 1;
  const x = z.x, y = z.y, w = wide * CELL_W, h = CELL_H - 4;
  leadRug(c, x, y, w, h);
  leadSign(c, 6 + signW + 4, z.headY + 2);
  if (wide > 1) jobBoard(c, x + CELL_W + 14, y + 12);
}

function leadRug(c: Ctx, x: number, y: number, w: number, h: number): void {
  px(c, mix(P.floorA, LEAD_TINT, 0.5), x, y, w, h);
  px(c, shade(LEAD_TINT, 0.25), x + 2, y + 2, w - 4, 1);
  px(c, shade(LEAD_TINT, 0.25), x + 2, y + h - 3, w - 4, 1);
}
function leadSign(c: Ctx, x: number, y: number): void {
  const label = ZONE_WORDS[lang].lead;
  obox(c, x, y, textWidth(label) + 13, 12, P.sign, { glint: false });
  px(c, LEAD_TINT, x + 2, y + 2, 3, 8);
  text(c, label, x + 8, y + 4, P.signText);
}

/** The building's front door: two glass leaves in the bottom wall. */
function entrance(c: Ctx, x: number, bottom: number): void {
  px(c, INK, x - 2, bottom - 11, 36, 11);
  for (const dx of [0, 17]) {
    px(c, "#cfe6f5", x + dx, bottom - 10, 15, 9);
    px(c, "#ffffff", x + dx + 2, bottom - 8, 4, 2);
  }
  for (const dx of [12, 18]) px(c, "#f0c75e", x + dx, bottom - 6, 2, 3);
}

/** One room: its carpet, four walls with a face to them, an open door at the front and the sign with its name. */
function roomBox(c: Ctx, z: Zone): void {
  const x0 = z.x - 2, x1 = z.x + z.cols * CELL_W + 2;
  const top = z.back ? z.headY : WALL_H;
  const wy = z.end + 3;
  const cap = shade(P.wall, 0.12);
  // Carpet in the room's own colour, over the building's floor so the theme still shows through.
  const pile = mix(P.floorA, z.tint, 0.5), weave = mix(P.floorA, shade(z.tint, -0.3), 0.5);
  px(c, pile, x0, top, x1 - x0, wy - top);
  for (let y = top + 1; y < wy; y += 2) {
    for (let x = x0 + ((y >> 1) % 2) * 2; x < x1; x += 4) px(c, weave, x, y, 1, 1);
  }
  let inside = top;
  if (z.back) {
    // Back wall, seen from the front.
    px(c, INK, x0, top, x1 - x0, 16);
    px(c, cap, x0 + 1, top + 1, x1 - x0 - 2, 2);
    px(c, P.wall, x0 + 1, top + 3, x1 - x0 - 2, 11);
    px(c, P.wallDark, x0 + 1, top + 12, x1 - x0 - 2, 2);
    inside = top + 16;
  }
  // The wall above throws a little shade on the carpet.
  c.globalAlpha = 0.16;
  px(c, INK, x0, inside, x1 - x0, 3);
  c.globalAlpha = 1;
  // Side walls.
  for (const sx of [x0, x1 - 4]) {
    px(c, INK, sx, top, 4, wy + 5 - top);
    px(c, cap, sx + 1, top + 1, 1, wy + 3 - top);
    px(c, P.wall, sx + 2, top + 1, 1, wy + 3 - top);
  }
  // Front wall with the doorway in it.
  const dx = z.x + DOOR_X;
  for (const [fx, fw] of [[x0, dx - x0], [dx + DOOR_W, x1 - dx - DOOR_W]] as const) {
    px(c, INK, fx, wy, fw, 5);
    px(c, cap, fx + 1, wy + 1, fw - 2, 2);
    px(c, P.wallDark, fx + 1, wy + 3, fw - 2, 1);
  }
  if (z.locked) {
    // The door shut in the doorway, with a padlock on it.
    px(c, INK, dx, wy, DOOR_W, 5);
    px(c, shade(P.shelf, 0.1), dx + 1, wy + 1, DOOR_W - 2, 3);
    padlock(c, dx + DOOR_W / 2 - 3, wy - 2);
  } else {
    // Doormat, and the door standing open into the corridor.
    px(c, shade(z.tint, -0.25), dx, wy, DOOR_W, 5);
    px(c, shade(z.tint, 0.2), dx + 2, wy + 1, DOOR_W - 4, 3);
    obox(c, dx - 2, wy + 3, 5, 11, shade(P.shelf, 0.1), { glint: false });
    px(c, "#f0c75e", dx + 1, wy + 9, 1, 2);
  }
  // Name sign, with a tab in the carpet's colour.
  const w = textWidth(z.label) + 13 + (z.locked ? 9 : 0);
  const sy = z.back ? top + 2 : z.headY + 2;
  obox(c, z.x + 4, sy, w, 12, P.sign, { glint: false });
  px(c, z.tint, z.x + 6, sy + 2, 3, 8);
  text(c, z.label, z.x + 12, sy + 4, P.signText);
  if (z.locked) padlock(c, z.x + 4 + w - 10, sy + 2);
  const n = z.members.length;
  if (!n) {
    const ew = textWidth(z.empty) + 8;
    obox(c, z.x + 8, z.y + 8, ew, 12, CREAM, { glint: false });
    text(c, z.empty, z.x + 12, z.y + 12, INK);
    return;
  }
  // The free place gets a rug and a plant: this is where a guest from another room stands.
  if (n % z.cols !== 0) {
    const fx = z.x + (n % z.cols) * CELL_W, fy = z.y + Math.floor(n / z.cols) * CELL_H;
    const rug = shade(z.tint, -0.2), trim = shade(z.tint, 0.35);
    px(c, rug, fx + 12, fy + 30, 40, 16);
    px(c, rug, fx + 10, fy + 32, 44, 12);
    px(c, trim, fx + 14, fy + 33, 36, 1);
    px(c, trim, fx + 14, fy + 42, 36, 1);
    px(c, trim, fx + 13, fy + 34, 1, 8);
    px(c, trim, fx + 50, fy + 34, 1, 8);
    plant(c, fx + 44, fy + 6);
  }
}

/** The manager's jobs, as the board in its corner shows them. */
let board = { waiting: 0, running: 0 };
/** Jobs already seen at work, so each hand-over is walked once. Undefined until the first list arrives. */
let jobsSeen: Set<string> | undefined;

export interface JobNote { id: string; from: string; to: string; state: string; task: string }

/**
 * The manager's jobs as the app reports them. The board in its corner shows the ones waiting for the person
 * and the ones at work; a job that has just started sends the manager to that colleague's desk with it.
 */
export function setJobs(list: JobNote[]): void {
  board = { waiting: list.filter((j) => j.state === "asked").length, running: list.filter((j) => j.state === "running").length };
  const running = list.filter((j) => j.state === "running");
  if (!jobsSeen) {
    jobsSeen = new Set(running.map((j) => j.id));
    return;
  }
  const now = performance.now();
  for (const j of running) {
    if (jobsSeen.has(j.id)) continue;
    jobsSeen.add(j.id);
    const free = trips.filter((x) => x.from === j.from).reduce((a, x) => Math.max(a, x.stayUntil + WALK_MS), now);
    const task = j.task.replace(/\s+/g, " ").trim();
    trips.push({ from: j.from, room: "", to: j.to, id: `job:${j.id}`, start: free, stayUntil: free + WALK_MS + STAY_MS, text: task.length > 60 ? task.slice(0, 60) + "…" : task, reading: false, job: true });
  }
}

/** A cork board, 34 by 24 pixels: a yellow note for each job waiting for the person, a white one for each at work. */
function jobBoard(c: Ctx, x: number, y: number): void {
  obox(c, x, y, 34, 24, "#a8743f", { glint: false });
  px(c, "#bf8a52", x + 2, y + 2, 30, 20);
  const notes = [...Array<string>(Math.min(board.waiting, 4)).fill("#ffe680"), ...Array<string>(Math.min(board.running, 6)).fill(CREAM)].slice(0, 6);
  notes.forEach((color, i) => {
    const nx = x + 4 + (i % 3) * 9, ny = y + 4 + Math.floor(i / 3) * 9;
    px(c, INK, nx, ny, 8, 8);
    px(c, color, nx + 1, ny + 1, 6, 6);
    px(c, shade(color, -0.25), nx + 2, ny + 3, 4, 1);
    px(c, shade(color, -0.25), nx + 2, ny + 5, 3, 1);
    px(c, "#e0605a", nx + 3, ny, 2, 1);
  });
  if (board.waiting) {
    // Something waits for the person: a red tab on the board's corner.
    px(c, INK, x + 27, y - 3, 8, 8);
    px(c, "#e0605a", x + 28, y - 2, 6, 6);
    px(c, CREAM, x + 30, y - 1, 2, 3);
    px(c, CREAM, x + 30, y + 3, 2, 1);
  }
}

/** A small brass padlock, 7 by 8 pixels: a shackle over a body with a keyhole. */
function padlock(c: Ctx, x: number, y: number): void {
  px(c, INK, x + 1, y, 5, 4);
  px(c, "#9aa3ad", x + 2, y + 1, 3, 3);
  px(c, INK, x + 3, y + 1, 1, 3);
  px(c, INK, x, y + 3, 7, 5);
  px(c, "#f0c75e", x + 1, y + 4, 5, 3);
  px(c, INK, x + 3, y + 5, 1, 1);
}

/** The work areas: walled rooms with a door each, and the common area, which is plain open floor with a sign. */
function zones(c: Ctx, L: Layout): void {
  for (const z of L.zones) {
    if (z.room) {
      roomBox(c, z);
      continue;
    }
    const w = textWidth(z.label) + 8;
    obox(c, 6, z.headY + 2, w, 12, P.sign, { glint: false });
    text(c, z.label, 10, z.headY + 6, P.signText);
    if (z.corner) managerCorner(c, z, w);
    if (!z.members.length) {
      const ew = textWidth(z.empty) + 8;
      obox(c, 10, z.y + 6, ew, 12, CREAM, { glint: false });
      text(c, z.empty, 14, z.y + 10, INK);
    }
  }
}

// ---------- visits ----------

/**
 * One walk across the office. A look goes to a room and stands on its rug; a question (`to`) goes to that
 * colleague's desk and waits there until the answer is in.
 */
interface Trip { from?: string; room: string; start: number; stayUntil: number; text: string; reading: boolean; to?: string; id?: string; answered?: number; failed?: boolean; job?: boolean }
const trips: Trip[] = [];
/** The newest visit already handled; undefined until the first list arrives, whose history is not replayed. */
let visitsSeen: string | undefined;
const WALK_MS = 2600;
const STAY_MS = 3600;
/** How long the answer stays on screen before the visitor walks back. */
const ANSWER_MS = 5200;
/** A question whose answer never arrives is given up after this long. */
const ASK_MAX_MS = 5 * 60_000;

/** A question as the app reports it: its first line starts the walk, its second one brings the answer. */
function setAsk(v: Trek, now: number): void {
  let trip = trips.find((x) => x.id !== undefined && x.id === v.id);
  if (!trip) {
    const free = trips.filter((x) => x.from === v.from).reduce((a, x) => Math.max(a, x.stayUntil + WALK_MS), now);
    trip = { from: v.from, room: v.room, to: v.to, id: v.id, start: free, stayUntil: free + WALK_MS + ASK_MAX_MS, text: v.text, reading: false };
    trips.push(trip);
  }
  if (!v.done) return;
  // The answer is shown once the visitor stands at the desk, however early it came.
  trip.answered = Math.max(now, trip.start + WALK_MS);
  trip.stayUntil = trip.answered + ANSWER_MS;
  trip.text = v.text;
  trip.failed = !!v.failed;
}

/** Visits as the app reports them. Each new one sends its visitor walking to that room, or that desk, and back. */
export function setVisits(list: Trek[]): void {
  const newest = list.reduce((a, v) => (v.at > a ? v.at : a), "");
  const now = performance.now();
  if (visitsSeen === undefined) {
    visitsSeen = newest;
    // History is not replayed, but a question still waiting for its answer is happening now.
    const closed = new Set(list.filter((v) => v.ask && v.done).map((v) => v.id));
    for (const v of list) if (v.ask && !v.done && !closed.has(v.id) && Date.now() - Date.parse(v.at) < ASK_MAX_MS) setAsk(v, now);
    return;
  }
  for (const v of list) {
    if (v.at <= visitsSeen) continue;
    if (v.ask) {
      setAsk(v, now);
      continue;
    }
    // Still in that room: the same trip, they just stay a little longer.
    const same = trips.find((x) => !x.to && x.from === v.from && x.room === v.room && now < x.stayUntil);
    if (same) {
      same.stayUntil = Math.max(same.stayUntil, Math.max(now, same.start + WALK_MS) + STAY_MS);
      same.text = v.text;
      same.reading = v.reading;
      continue;
    }
    const free = trips.filter((x) => x.from === v.from).reduce((a, x) => Math.max(a, x.stayUntil + WALK_MS), now);
    trips.push({ from: v.from, room: v.room, start: free, stayUntil: free + WALK_MS + STAY_MS, text: v.text, reading: v.reading });
  }
  if (newest > visitsSeen) visitsSeen = newest;
}

/** Members who are out on a visit right now. */
function awayNow(t: number): Set<string> {
  const out = new Set<string>();
  for (const tr of trips) if (tr.from && t >= tr.start && t < tr.stayUntil + WALK_MS) out.add(tr.from);
  return out;
}

/** Colleagues who have a visitor at their desk with a question: at work on it, or done answering. */
function askedNow(t: number): Map<string, "working" | "done"> {
  const out = new Map<string, "working" | "done">();
  for (const tr of trips) {
    if (!tr.to || tr.job || t < tr.start + WALK_MS || t >= tr.stayUntil) continue;
    // Someone asked twice at once keeps working until the last answer is out.
    const state = tr.answered !== undefined && t >= tr.answered && !tr.failed ? "done" : "working";
    if (out.get(tr.to) !== "working") out.set(tr.to, state);
  }
  return out;
}

/** What the last drawn frame showed, for tests: where everyone sits and who is walking. */
export interface SceneProbe {
  zones: { key: string; label: string; room: boolean; x: number; cols: number; members: string[] }[];
  walkers: { from?: string; room: string; to?: string; phase: "going" | "there" | "back"; x: number; y: number; text: string; answered: boolean }[];
  asked: Record<string, string>;
  /** Scene width, and the top-left corner of each member's desk place, in scene pixels. */
  w: number;
  desks: Record<string, [number, number]>;
  /** Furniture and wall pieces: left, top, width and height. */
  pieces: Record<string, number[]>;
  /** Members drawn asleep in the break room, and members whose chair is empty because they are out on a visit. */
  resting: string[];
  away: string[];
}
let probe: SceneProbe = { zones: [], walkers: [], asked: {}, w: 0, desks: {}, pieces: {}, resting: [], away: [] };
export function sceneProbe(): SceneProbe {
  return probe;
}

/**
 * Draws everyone who is on a visit. A look: out of their own door, into the other room, a look around on the
 * rug, and back. A question: to the colleague's desk, where they stand beside the colleague until the answer.
 */
function walkers(c: Ctx, L: Layout, deskAt: Map<string, [number, number]>, t: number, labels: Label[]): void {
  for (let i = trips.length - 1; i >= 0; i--) {
    const tr = trips[i]!;
    if (t >= tr.stayUntil + WALK_MS) {
      trips.splice(i, 1);
      continue;
    }
    if (t < tr.start) continue;
    const everyone = L.zones.flatMap((z) => z.members);
    const host = tr.to ? everyone.find((m) => m.id === tr.to) : undefined;
    const hostDesk = host ? deskAt.get(host.id) : undefined;
    const target = host ? L.zones.find((z) => z.members.includes(host)) : L.zones.find((z) => z.key === `room:${tr.room}`);
    if (!target || (tr.to && !hostDesk)) continue;
    const who = tr.from ? everyone.find((m) => m.id === tr.from) : undefined;
    const desk = who ? deskAt.get(who.id) : undefined;
    // Someone Crewroom could not place comes in from the lobby.
    const home: [number, number] = desk ? [desk[0] + 25, desk[1] + 5] : [20, L.h - 26];
    const homeZone = who ? L.zones.find((z) => z.members.includes(who)) : undefined;
    // Just outside the doorway, in the corridor.
    const door = (z: Zone): [number, number] => z.door ?? [z.x + DOOR_X + 1, z.end - 12];
    const n = places(target);
    // With a question they stand behind the desk, beside the colleague. For a look they stand on the rug at
    // the free desk place; in a full room, just inside the door.
    const spot: [number, number] =
      hostDesk ? [hostDesk[0] + 42, hostDesk[1] + 5]
      : target.guest ? target.guest
      : n === 0 ? [target.x + 25, target.y + 14]
      : n % target.cols !== 0 ? [target.x + (n % target.cols) * CELL_W + 25, target.y + Math.floor(n / target.cols) * CELL_H + 16]
      : [target.x + DOOR_X + 1, target.end - 30];
    const pts: [number, number][] = [home];
    // On a drawn map without a door on the way, they walk straight.
    if (homeZone !== target && target.door !== null && homeZone?.door !== null) {
      if (homeZone?.room) pts.push(door(homeZone));
      if (target.room) {
        // Along the corridor first, then across to the other door.
        const d0 = pts[pts.length - 1]!, d1 = door(target);
        if (homeZone?.room && d0[1] !== d1[1]) pts.push([d1[0], d0[1]]);
        pts.push(d1);
      }
    }
    pts.push(spot);
    const lens = pts.slice(1).map((p, j) => Math.hypot(p[0] - pts[j]![0], p[1] - pts[j]![1]));
    const total = lens.reduce((a, b) => a + b, 0) || 1;
    const along = (k: number): [number, number] => {
      const e = Math.min(1, Math.max(0, k));
      let d = e * e * (3 - 2 * e) * total;
      for (let j = 0; j < lens.length; j++) {
        if (d <= lens[j]! || j === lens.length - 1) {
          const f = lens[j]! ? Math.min(1, d / lens[j]!) : 1;
          return [pts[j]![0] + (pts[j + 1]![0] - pts[j]![0]) * f, pts[j]![1] + (pts[j + 1]![1] - pts[j]![1]) * f];
        }
        d -= lens[j]!;
      }
      return spot;
    };
    const going = t < tr.start + WALK_MS;
    const there = !going && t < tr.stayUntil;
    const [fx, fy] = going ? along((t - tr.start) / WALK_MS) : there ? spot : along(1 - (t - tr.stayUntil) / WALK_MS);
    const x = Math.round(fx), y = Math.round(fy);
    person(c, x, y, who ? lookFor(who.id, !!who.profile) : visitorLook(), { bob: there ? 0 : Math.floor(t / 130) % 2 });
    if (who?.profile) badge(c, x, y);
    const answered = tr.answered !== undefined && t >= tr.answered;
    probe.walkers.push({ from: tr.from, room: tr.room, to: tr.to, phase: going ? "going" : there ? "there" : "back", x, y, text: tr.text, answered });
    if (host && tr.job) {
      // A job: the manager carries the task to the colleague's desk and leaves it there.
      if (going) labels.push({ text: `→ ${host.name}`, x: x + 7, y: y + 24, maxW: 96 });
      else if (there && tr.text) labels.push({ text: `${ZONE_WORDS[lang].task}: ${tr.text}`, x: hostDesk![0] + 32, y: hostDesk![1] + 74, maxW: 150 });
      if (going) sign(c, "book", x + 3, y - 11);
      continue;
    }
    if (host) {
      // A question: the visitor asks until the colleague has answered. The answer hangs under the colleague's desk.
      if (there && !answered) bubble(c, x + 7, y - 12, "?", t);
      if (going) labels.push({ text: `→ ${host.name}`, x: x + 7, y: y + 24, maxW: 96 });
      else if (there && tr.text) labels.push({ text: answered ? `${host.name}: ${tr.text}` : `? ${tr.text}`, x: hostDesk![0] + 32, y: hostDesk![1] + 74, maxW: 150 });
      continue;
    }
    if (there) sign(c, tr.reading ? "book" : "magnifier", x + 3, y - 11 - (Math.floor(t / 500) % 2));
    const name = rooms.find((r) => r.id === tr.room)?.name ?? "";
    if (going) labels.push({ text: `→ ${name}`, x: x + 7, y: y + 24, maxW: 96 });
    else if (there && tr.text) labels.push({ text: tr.text, x: x + 7, y: y + 24, maxW: 110 });
  }
}

const AREA_ORDER = (a: string, b: string) => a.localeCompare(b);

/** The map of the office as it is on screen, so drawing by hand starts from what the person sees. */
function toMap(L: Layout): FloorMap {
  const rooms = L.zones.filter((z) => z.room);
  const chars = "abcdefghijklmnopqrstuvwxyz";
  // Whole cells only, so the drawn map is never wider than the window it came from.
  const map = blank(Math.floor(L.w / T), Math.ceil((L.h - WALL_H) / T), (cx, cy) => {
    const x = cx * T + T / 2, y = cy * T + T / 2 + WALL_H;
    if (x >= L.breakX) return BREAK;
    const i = rooms.findIndex((z) => x >= z.x - 2 && x < z.x + z.cols * CELL_W + 2 && y >= (z.back ? z.headY : WALL_H) && y < z.end + 4);
    return i >= 0 ? chars[i % 26]! : COMMON;
  });
  rooms.forEach((z, i) => {
    map.rooms[chars[i % 26]!] = z.key.slice(5);
    // The door is where the automatic room had it: in its front wall.
    const cx = Math.floor((z.x + DOOR_X + DOOR_W / 2) / T), cy = Math.floor((z.end + 3 - WALL_H) / T);
    for (let y = cy; y >= 0; y--) {
      if (cell(map, cx, y) === chars[i % 26] && cell(map, cx, y + 1) !== chars[i % 26]) {
        map.doors.push(`${cx},${y},S`);
        break;
      }
    }
  });
  for (const z of L.zones) {
    z.members.forEach((m, i) => {
      const s = z.spots?.[i];
      if (s) map.desks[m.id] = { x: z.x + s.x, y: z.y + s.y - WALL_H };
    });
  }
  return map;
}

/** The areas of a drawn map as zones: desks placed on their floor, the manager first on the common floor. */
function mapLayout(saved: FloorMap, members: MemberView[]): Layout {
  const m = withRooms(saved, rooms.map((r) => r.id));
  const zones = zoneList(members, rooms, true);
  const used: Spot[] = [];
  const w = m.cols * T, h = m.rows * T + WALL_H;
  const cells = (ch: string) => m.cells.flatMap((r, y) => [...r].flatMap((c, x) => (c === ch ? [{ x: x * T, y: y * T }] : [])));
  const common = zones[zones.length - 1]!;
  const stand = cells(COMMON)[0] ?? { x: 0, y: 0 };
  for (const z of zones) {
    const ch = z.room ? Object.keys(m.rooms).find((c) => m.rooms[c] === z.key.slice(5)) : COMMON;
    let ids = z.members.map((x) => x.id);
    // A member whose room has no floor stands in the common area.
    let spots: (Spot | undefined)[] = ids.map(() => undefined);
    if (ch && cells(ch).length) {
      if (z.corner) {
        // The manager goes first, and the place beside the desk is kept for the job board.
        const [lead] = placeInArea(m, [ids[0]!], ch, used);
        if (lead) used.push({ x: lead.x + CELL_W, y: lead.y });
        spots = [lead, ...placeInArea(m, ids.slice(1), ch, used)];
      } else spots = placeInArea(m, ids, ch, used);
    }
    z.homeless = new Set(ids.filter((_, i) => !spots[i]));
    const at = ch ? (cells(ch)[0] ?? stand) : stand;
    z.spots = spots.map((s, i) => s ?? { x: at.x + (i % 4) * 16, y: at.y + Math.floor(i / 4) * 16 });
    z.x = 0;
    z.y = WALL_H;
    z.cols = 1;
    z.headY = WALL_H + at.y - 2;
    z.end = h;
    const mine = m.doors.map((d) => d.split(",")).filter(([x, y, s]) => ch && z.room && [cell(m, +x!, +y!), s === "S" ? cell(m, +x!, +y! + 1) : cell(m, +x! + 1, +y!)].includes(ch))[0];
    // The open floor needs no door; a room without one makes visitors walk straight.
    z.door = !z.room ? undefined : mine ? [+mine[0]! * T + 1 + (mine[2] === "E" ? T - 8 : 0), WALL_H + +mine[1]! * T + (mine[2] === "S" ? T - 12 : 0)] : null;
    const free = ch ? placeInArea(m, ["\0guest"], ch, [...used])[0] : undefined;
    z.guest = free ? [free.x + 25, WALL_H + free.y + 16] : [at.x, WALL_H + at.y];
  }
  const brk = cells(BREAK);
  return { w, h, officeW: w, breakX: brk.length ? Math.min(...brk.map((c) => c.x)) : w, cols: 1, zones: [...zones.filter((z) => z !== common), common], end: h };
}

/** Floors, walls, doors and signs of a drawn map. */
function mapScene(c: Ctx, L: Layout, m: FloorMap, sceneW: number, sceneH: number, t: number): boolean {
  const chars = [...new Set(m.cells.join(""))].filter((x) => x !== OUT).sort(AREA_ORDER);
  const each = (fn: (ch: string, x: number, y: number, cx: number, cy: number) => void) =>
    m.cells.forEach((r, cy) => [...r].forEach((ch, cx) => fn(ch, cx * T, cy * T + WALL_H, cx, cy)));
  px(c, shade(P.trim, -0.6), 0, 0, sceneW, sceneH);
  for (const ch of chars) {
    const style = m.styles[ch];
    c.save();
    c.beginPath();
    each((a, x, y) => { if (a === ch) c.rect(x, y, T, T); });
    c.clip();
    if (ch === BREAK && !style?.floor) {
      each((a, x, y) => {
        if (a !== BREAK) return;
        for (let j = 0; j < T; j += 8) for (let i = 0; i < T; i += 8) px(c, ((x + i + y + j - WALL_H) / 8) % 2 ? P.breakA : P.breakB, x + i, y + j, 8, 8);
      });
    } else {
      floorAs(c, style?.floor, 0, L.w, WALL_H, L.h);
      const z = m.rooms[ch] ? L.zones.find((z) => z.key === `room:${m.rooms[ch]}`) : undefined;
      // A room keeps its colour unless the person chose its floor.
      if (z && !style?.floor) {
        c.globalAlpha = 0.45;
        px(c, z.tint, 0, WALL_H, L.w, L.h - WALL_H);
        c.globalAlpha = 1;
      }
    }
    c.restore();
  }
  // Outer walls: every stretch of floor with nothing above it has a wall standing behind it.
  const runs: { x: number; y: number; w: number }[] = [];
  m.cells.forEach((r, cy) => {
    for (let cx = 0; cx < m.cols; cx++) {
      if (r[cx] === OUT || cell(m, cx, cy - 1) !== OUT) continue;
      const last = runs[runs.length - 1];
      if (last && last.y === cy * T && last.x + last.w === cx * T) last.w += T;
      else runs.push({ x: cx * T, y: cy * T, w: T });
    }
  });
  const main = [...runs].sort((a, b) => a.y - b.y || b.w - a.w)[0];
  for (const run of runs) {
    // Each area along the stretch paints its own wall.
    for (let x = run.x, end = x; x < run.x + run.w; x = end) {
      const ch = cell(m, x / T, run.y / T);
      while (end < run.x + run.w && cell(m, end / T, run.y / T) === ch) end += T;
      c.save();
      c.beginPath();
      c.rect(x, run.y, end - x, WALL_H);
      c.clip();
      c.translate(0, run.y);
      wallAs(c, m.styles[ch]?.wall, { ...L, w: m.cols * T });
      c.restore();
      if (x > run.x) px(c, INK, x - 1, run.y, 2, WALL_H);
    }
    px(c, INK, run.x, run.y, run.w, 1);
    px(c, INK, run.x, run.y, 1, WALL_H);
    px(c, INK, run.x + run.w - 1, run.y, 1, WALL_H);
  }
  // Edges: around the building, and between areas.
  each((ch, x, y, cx, cy) => {
    if (ch === OUT) return;
    if (cell(m, cx - 1, cy) === OUT) px(c, INK, x, y, 2, T);
    if (cell(m, cx + 1, cy) === OUT) px(c, INK, x + T - 2, y, 2, T);
    if (cell(m, cx, cy + 1) === OUT) px(c, INK, x, y + T - 3, T, 3);
    for (const [side, other] of [["E", cell(m, cx + 1, cy)], ["S", cell(m, cx, cy + 1)]] as const) {
      if (other === OUT || other === ch) continue;
      const vertical = side === "E";
      const [wx, wy, ww, wh] = vertical ? [x + T - 2, y, 4, T] : [x, y + T - 2, T, 4];
      const roomed = m.rooms[ch] || m.rooms[other];
      if (!roomed) {
        px(c, INK, vertical ? x + T - 1 : wx, vertical ? wy : y + T - 1, vertical ? 1 : ww, vertical ? wh : 1);
        continue;
      }
      const locked = [ch, other].some((a) => L.zones.find((z) => z.key === `room:${m.rooms[a]}`)?.locked);
      if (m.doors.includes(`${cx},${cy},${side}`)) {
        px(c, locked ? INK : shade(P.shelf, 0.1), wx, wy, ww, wh);
        if (locked) {
          px(c, shade(P.shelf, 0.1), wx + 1, wy + 1, ww - 2, wh - 2);
          padlock(c, wx + (ww >> 1) - 3, wy + (wh >> 1) - 4);
        } else {
          px(c, "#f0c75e", wx, wy, vertical ? ww : 2, vertical ? 2 : wh);
          px(c, "#f0c75e", vertical ? wx : wx + ww - 2, vertical ? wy + wh - 2 : wy, vertical ? ww : 2, vertical ? 2 : wh);
        }
        continue;
      }
      px(c, INK, wx, wy, ww, wh);
      const skin = WALLS[m.styles[m.rooms[ch] ? ch : other]?.wall ?? ""]?.color ?? P.wall;
      px(c, skin, vertical ? wx + 1 : wx, vertical ? wy : wy + 1, vertical ? 2 : ww, vertical ? wh : 2);
    }
  });
  // Walls across a room have a face, like the back wall, and a doorway with its door standing open.
  each((ch, x, y, cx, cy) => {
    const other = cell(m, cx, cy + 1);
    if (ch === OUT || other === OUT || other === ch || !(m.rooms[ch] || m.rooms[other])) return;
    const skin = WALLS[m.styles[m.rooms[ch] ? ch : other]?.wall ?? ""]?.color ?? P.wall;
    const line = y + T;
    if (!m.doors.includes(`${cx},${cy},S`)) {
      px(c, INK, x, line - 12, T, 15);
      px(c, shade(skin, 0.12), x, line - 11, T, 2);
      px(c, skin, x, line - 9, T, 9);
      px(c, shade(skin, -0.12), x, line, T, 2);
      if (cell(m, cx - 1, cy) === OUT) px(c, INK, x, line - 12, 2, 15);
      if (cell(m, cx + 1, cy) === OUT) px(c, INK, x + T - 2, line - 12, 2, 15);
      c.globalAlpha = 0.16;
      px(c, INK, x, line + 3, T, 3);
      c.globalAlpha = 1;
      return;
    }
    const z = L.zones.find((z) => z.room && [m.rooms[ch], m.rooms[other]].includes(z.key.slice(5)));
    const tint = z?.tint ?? P.shelf;
    const locked = [ch, other].some((a) => L.zones.find((z) => z.key === `room:${m.rooms[a]}`)?.locked);
    // The posts beside the doorway; the right one stays inside this cell, or the next wall would cover it.
    for (const sx of [x - 2, x + T - 2]) px(c, INK, sx, line - 12, 2, 15);
    px(c, shade(tint, -0.25), x, line - 2, T, 5);
    px(c, shade(tint, 0.2), x + 2, line - 1, T - 4, 3);
    if (locked) {
      obox(c, x, line - 12, T, 14, shade(P.shelf, 0.1), { glint: false });
      padlock(c, x + T / 2 - 3, line - 8);
    } else {
      obox(c, x - 2, line, 5, 11, shade(P.shelf, 0.1), { glint: false });
      px(c, "#f0c75e", x + 1, line + 6, 1, 2);
    }
  });
  // The break room's sign hangs on the back wall only when the break room is right under it.
  const breakBelow = !!main && main.x + main.w > L.breakX + 60 && cell(m, Math.floor((L.breakX + 8) / T), main.y / T) === BREAK;
  // The decoration hangs on the main stretch of wall; the others only get windows.
  for (const run of runs) {
    wallTop = run.y;
    const hang: typeof piece = (cc, key, x, y, w, h, paint, onWall) => {
      // What does not fit on this stretch is left off it, and so is a break room sign with no break room below.
      const under = (at: number) => cell(m, Math.floor((run.x + at) / T), run.y / T);
      if ((key === "sign" && !breakBelow) || x < 0 || x + w > run.w || (key.startsWith("window:") && under(x) !== under(x + w - 1))) return [0, 0];
      return piece(cc, key, run.x + x, run.y + y, w, h, () => { cc.save(); cc.translate(run.x, run.y); paint(); cc.restore(); }, onWall);
    };
    if (run === main) {
      const split = L.breakX - run.x;
      const brk = breakBelow && split > 60 && split < run.w - 40;
      // Without a break room end, the clock and picture stop short of the bookshelf.
      wallDecor(c, { w: run.w, officeW: brk ? split : run.w - 40, breakX: brk ? split : Math.max(0, run.w - 150) }, t, hang);
    } else if (!TH.noWindows && m.windows !== "none") {
      for (let x = 16, i = 0; x + 34 < run.w; x += 84, i++) hang(c, `window:${run.x},${run.y}:${i}`, x, 4, 34, 20, () => windowPane(c, x, 4, 34, 20, t), true);
    }
  }
  wallTop = 0;
  return breakBelow;
}

/** The lowest stretch of open floor wide enough for the front door, with nothing under it. */
function frontWall(m: FloorMap): { x0: number; x1: number; y: number } | undefined {
  for (let cy = m.rows - 1; cy >= 0; cy--) {
    for (let cx = 0, run = 0; cx < m.cols; cx++) {
      run = cell(m, cx, cy) === COMMON && cell(m, cx, cy + 1) === OUT ? run + 1 : 0;
      if (run < 4) continue;
      let end = cx + 1;
      while (cell(m, end, cy) === COMMON && cell(m, end, cy + 1) === OUT) end++;
      return { x0: (cx + 1 - run) * T, x1: end * T, y: (cy + 1) * T + WALL_H };
    }
  }
  return undefined;
}

/** The areas' names, painted over the furniture so nothing hides them. */
function mapSigns(c: Ctx, L: Layout, m: FloorMap, breakBelow: boolean): void {
  if (!breakBelow) {
    const cy = m.cells.findIndex((r) => r.includes(BREAK));
    if (cy >= 0) {
      const x = m.cells[cy]!.indexOf(BREAK) * T + 40, y = cy * T + WALL_H + 3, label = TH.sign[lang].filter(Boolean).join(" ");
      obox(c, x, y, textWidth(label) + 8, 12, P.sign, { glint: false });
      text(c, label, x + 4, y + 4, P.signText);
    }
  }
  for (const z of L.zones) {
    const ch = z.room ? Object.keys(m.rooms).find((k) => m.rooms[k] === z.key.slice(5)) : COMMON;
    if (!ch || !m.cells.join("").includes(ch)) continue;
    const sx = (m.cells.find((r) => r.includes(ch))!.indexOf(ch)) * T + 4, sy = z.headY + 5;
    const w = textWidth(z.label) + (z.room ? 13 : 8) + (z.locked ? 9 : 0);
    obox(c, sx, sy, w, 12, P.sign, { glint: false });
    if (z.room) px(c, z.tint, sx + 2, sy + 2, 3, 8);
    text(c, z.label, sx + (z.room ? 8 : 4), sy + 4, P.signText);
    if (z.locked) padlock(c, sx + w - 10, sy + 2);
  }
}

/** Furniture the person added. */
function extras(c: Ctx, m: FloorMap): void {
  for (const e of m.extra) {
    const x = e.x, y = e.y;
    const paint: Record<string, [number, number, () => void]> = {
      plant: [14, 14, () => plant(c, x, y)],
      couch: [45, 17, () => {
        obox(c, x + 2, y, 40, 10, shade(P.couch, -0.08));
        obox(c, x + 2, y + 8, 40, 9, P.couch);
        obox(c, x, y + 4, 5, 13, shade(P.couch, -0.15));
        obox(c, x + 40, y + 4, 5, 13, shade(P.couch, -0.15));
      }],
      rug: [48, 20, () => {
        obox(c, x, y, 48, 20, P.rug, { glint: false });
        px(c, P.rugLine, x + 4, y + 5, 40, 1);
        px(c, P.rugLine, x + 4, y + 14, 40, 1);
      }],
      shelf: [28, 30, () => shelf(c, x, y, 28, 30, e.x + e.y)],
      table: [40, 22, () => {
        obox(c, x, y, 40, 10, P.table);
        obox(c, x + 2, y + 9, 36, 5, shade(P.table, -0.2), { glint: false });
        px(c, INK, x + 4, y + 14, 3, 8);
        px(c, INK, x + 33, y + 14, 3, 8);
      }],
      meeting: [72, 40, () => {
        const chair = (cx: number, cy: number) => obox(c, cx, cy, 12, 9, shade(P.couch, -0.1), { glint: false });
        for (const i of [0, 1, 2]) chair(x + 10 + i * 20, y);
        obox(c, x, y + 8, 72, 20, P.table);
        obox(c, x + 2, y + 26, 68, 5, shade(P.table, -0.2), { glint: false });
        px(c, CREAM, x + 18, y + 14, 9, 6);
        px(c, CREAM, x + 44, y + 17, 9, 6);
        for (const i of [0, 1, 2]) chair(x + 10 + i * 20, y + 30);
      }],
      board: [44, 30, () => {
        obox(c, x, y, 44, 22, "#f4f4f0", { glint: false });
        px(c, "#4f7cff", x + 5, y + 5, 18, 2);
        px(c, "#4f7cff", x + 5, y + 10, 28, 1);
        px(c, "#e0605a", x + 5, y + 14, 14, 1);
        px(c, "#3cc49a", x + 30, y + 13, 8, 5);
        for (const lx of [6, 35]) px(c, INK, x + lx, y + 22, 3, 8);
      }],
    };
    const k = paint[e.kind];
    if (k) piece(c, `x:${e.id}`, x, y, k[0], k[1], k[2]);
  }
}

/** Areas of the drawn map where somebody has no floor for a desk. */
export function noSpace(): { area: string; label: string }[] {
  if (!floorPlan?.map || !drawn) return [];
  return drawn.zones.filter((z) => z.homeless?.size).map((z) => ({ area: z.room ? `room:${z.key.slice(5)}` : COMMON, label: z.label }));
}

/** The floor with more space for that area; a room that has no floor yet gets its first. */
export function grown(area: string): Floor | undefined {
  if (!floorPlan?.map) return;
  const map = { ...floorPlan.map, rooms: { ...floorPlan.map.rooms } };
  const ch = area.startsWith("room:") ? roomChar(map, area.slice(5)) : area;
  return { ...floorPlan, map: makeRoom(map, ch) };
}

/** Scene width a drawn map needs; 0 when the office draws itself and takes the window's width. */
export function sceneWidth(): number {
  const m = floorPlan?.map;
  return m ? m.cols * T : 0;
}

/** `live` is the real office: it shows the rooms and the visits. Without it (a theme preview) everyone is on the open floor. */
export function draw(c: Ctx, w: number, h: number, state: OfficeState | undefined, selected: string | undefined, t: number, live = false): DrawResult {
  const map = live && state && floorPlan?.map ? withRooms(floorPlan.map, rooms.map((r) => r.id)) : undefined;
  const L = map ? mapLayout(map, state!.members) : layout(w, h, state ? zoneList(state.members, live ? rooms : [], live) : []);
  const hits: Hit[] = [];
  const labels: Label[] = [];
  arranging = live ? { w, h } : undefined;
  if (live) pieces = [];
  const breakBelow = map ? mapScene(c, L, map, w, h, t) : (room(c, L, t), false);
  if (state && !map) zones(c, L);
  if (live) drawn = L;
  let held: (() => void) | undefined;
  let seats: [number, number][] = [];
  let spots: [number, number][] = [];
  if (map) {
    const box = (ch: string) => {
      const at = map.cells.flatMap((r, y) => [...r].flatMap((cc, x) => (cc === ch ? [[x * T, y * T + WALL_H] as const] : [])));
      if (!at.length) return;
      return { x0: Math.min(...at.map((a) => a[0])), x1: Math.max(...at.map((a) => a[0])) + T, y0: Math.min(...at.map((a) => a[1])), y1: Math.max(...at.map((a) => a[1])) + T };
    };
    const b = box(BREAK), f = box(COMMON) ?? { x0: 0, x1: L.w, y0: WALL_H, y1: L.h };
    if (b) seats = breakRoom(c, { breakX: b.x0, w: b.x1, h: b.y1 }, b.y0 + 16);
    else couchFront = () => undefined;
    const front = frontWall(map);
    spots = front ? lobby(c, { officeW: front.x1, h: front.y - 8 }, front.x0) : lobby(c, { officeW: f.x1, h: f.y1 }, f.x0);
    if (front) entrance(c, front.x0 + 14, front.y);
    const lead = L.zones.find((z) => z.corner);
    const at = lead && !lead.homeless?.has(lead.members[0]!.id) ? lead.spots![0] : undefined;
    // The corner is two desks wide only where that is still open floor.
    const wide = !!at && fits(map, COMMON, { x: at.x + CELL_W, y: at.y });
    if (at) leadRug(c, at.x + 2, WALL_H + at.y, (wide ? CELL_W * 2 : CELL_W) - 4, CELL_H - 4);
    extras(c, map);
    // The manager's board stands beside its desk, under its sign.
    if (at && wide) {
      jobBoard(c, at.x + CELL_W + 14, WALL_H + at.y + 14);
      leadSign(c, at.x + CELL_W + 8, WALL_H + at.y);
    }
    mapSigns(c, L, map, breakBelow);
  } else {
    seats = breakRoom(c, L);
    spots = lobby(c, L);
  }
  // The sign sits where the plant stood, so the plant moves out of the corner once the zones are drawn.
  if (!state) plant(c, 2, WALL_H);
  if (!state) {
    couchFront();
    return { hits, labels };
  }

  const sleepers: (() => void)[] = [];
  let seat = 0;
  const away = live ? awayNow(t) : new Set<string>();
  const asked = live ? askedNow(t) : new Map<string, "working" | "done">();
  if (live) probe = { zones: L.zones.map((z) => ({ key: z.key, label: z.label, room: z.room, x: z.x, cols: z.cols, members: z.members.map((m) => m.id) })), walkers: [], asked: Object.fromEntries(asked), w, desks: {}, pieces: {}, resting: [], away: [...away] };
  const deskAt = new Map<string, [number, number]>();
  const placed = L.zones.flatMap((z) => z.members.map((m, i) => ({ m, i, z })));
  placed.forEach(({ m, i, z }) => {
    const at = z.cols > 1 ? placeOf(z, i) : i;
    const col = at % z.cols, row = Math.floor(at / z.cols);
    const spot = z.spots?.[i] ?? { x: col * CELL_W, y: row * CELL_H };
    const x = z.x + spot.x, y = z.y + spot.y;
    const look = lookFor(m.id, !!m.profile);
    deskAt.set(m.id, [x, y]);
    if (live) probe.desks[m.id] = [x, y];
    const desk = (dx: number, dy: number) => deskCell(c, x + dx, y + dy, m, look, m.id === selected, t, away.has(m.id), asked.get(m.id));
    // A desk in the hand is drawn last, above the others.
    if (live && dragging?.key === `desk:${m.id}`) held = () => desk(dragging!.dx, dragging!.dy);
    else if (z.homeless?.has(m.id)) {
      // No floor for a desk: they stand where their area is, with their name.
      person(c, x, y, look);
      plate(c, x + 7, y + 22, m.name, m.activity.presence, !!m.profile);
      hits.push({ id: m.id, kind: "member", x, y, w: 14, h: 22 });
      return;
    } else desk(0, 0);
    hits.push({ id: m.id, kind: "member", x, y, w: CELL_W, h: 64 });
    const tool = m.profile?.tool;
    labels.push({ text: m.role, x: x + 32, y: y + 62, maxW: CELL_W - 4, ...(tool ? { sub: { text: toolName(tool), color: toolColor(tool) } } : {}) });
    if (m.activity.presence === "off") {
      // The couch seat stays theirs while they are out on a visit or up answering a question.
      // Without a free place to rest they doze at their own desk.
      const s = seats[seat++] ?? (map ? ([x + 25, y + 13] as [number, number]) : undefined);
      if (!s || away.has(m.id) || asked.has(m.id)) return;
      if (live) probe.resting.push(m.id);
      const [sx, sy] = s;
      const onCouch = seat <= 4;
      sleepers.push(() => {
        if (!onCouch) {
          obox(c, sx - 3, sy + 9, 20, 9, shade(P.cushion, -0.1));
          px(c, shade(P.cushion, 0.3), sx, sy + 11, 14, 1);
        }
        person(c, sx, sy, look, { seated: true, sleep: true, bob: Math.floor((t + sx * 40) / 1100) % 2 });
      });
      sleepers.push(() => {
        bubble(c, sx + 11, sy - 11 - (Math.floor((t + sx * 70) / 900) % 3), "z", t);
        if (m.id === selected) px(c, STATE.select, sx, sy + 19, 14, 2);
      });
      hits.push({ id: m.id, kind: "member", x: sx, y: sy - 4, w: 14, h: 22 });
    }
  });
  for (let i = 0; i < sleepers.length; i += 2) sleepers[i]!();
  couchFront();
  for (let i = 1; i < sleepers.length; i += 2) sleepers[i]!();

  const vlook = visitorLook();
  state.visitors.slice(0, spots.length).forEach((v: Visitor, i) => {
    const [x, y] = spots[i]!;
    person(c, x, y, vlook, { bob: Math.floor((t + i * 300) / 500) % 2 });
    bubble(c, x + 7, y - 12, "?", t);
    hits.push({ id: v.key, kind: "visitor", x, y, w: 14, h: 22 });
  });
  // A visitor whose chat was closed does not blink out: they turn and walk out through the front of the lobby.
  const here = new Map<string, [number, number]>();
  state.visitors.slice(0, spots.length).forEach((v: Visitor, i) => here.set(v.key, spots[i]!));
  for (const [key, at] of lobbyPrev) if (!here.has(key)) leavers.push({ x: at[0], y: at[1], since: t });
  lobbyPrev = here;
  for (let i = leavers.length - 1; i >= 0; i--) {
    const l = leavers[i]!;
    const p = (t - l.since) / LEAVE_MS;
    if (p >= 1 || p < 0) {
      leavers.splice(i, 1);
      continue;
    }
    person(c, l.x, l.y + Math.round(p * 34), vlook, { bob: Math.floor(t / 130) % 2 });
  }
  if (live) walkers(c, L, deskAt, t, labels);
  held?.();
  if (live) drawn = L;
  if (map && handles) {
    for (const e of edges(map)) {
      const across = e.line * T, a = e.from * T, len = (e.to - e.from) * T;
      const flat = e.axis === "y";
      let mid = a + len / 2;
      if (flat && map.doors.includes(`${Math.floor(mid / T)},${e.line - 1},S`)) mid += 24;
      px(c, "#ffcc33", flat ? a : across - 1, (flat ? across - 1 : a) + WALL_H, flat ? len : 2, flat ? 2 : len);
      obox(c, (flat ? mid - 7 : across - 3), (flat ? across - 3 : mid - 7) + WALL_H, flat ? 14 : 6, flat ? 6 : 14, "#ffcc33", { glint: false });
    }
  }
  if (live && preview) {
    const [[ax, ay], [bx, by]] = preview;
    c.globalAlpha = 0.35;
    px(c, "#ffcc33", Math.min(ax, bx) * T, Math.min(ay, by) * T + WALL_H, (Math.abs(ax - bx) + 1) * T, (Math.abs(ay - by) + 1) * T);
    c.globalAlpha = 1;
  }
  if (live) probe.pieces = Object.fromEntries(pieces.map((p) => [p.key, [p.x, p.y, p.w, p.h]]));
  arranging = undefined;
  return { hits, labels };
}
