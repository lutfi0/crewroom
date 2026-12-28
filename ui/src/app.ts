import type { MemberView, OfficeState, SessionRef } from "@crewroom/core";
import { demoApi } from "./demo.js";
import { officeTabs, type OfficeTab } from "./offices.js";
import { type DeskRow, type DeskTalk, initDesk, type TermApi } from "./desk.js";
import { ago, aiName, appName, busyText, day, type Key, lang, setLang, t, time, toolName, where } from "./i18n.js";
import type { Floor } from "./floor/plan.js";
import { createEditor, type Seated } from "./floor/editor.js";
import { cancelDrag, currentTheme, drag, draw, drawLoading, drop, editFloor, grab, sceneWidth, takeSeat, turnDesk, setFloor, type Hit, portrait, roomTint, SCALE, sceneHeight, setAgentInfo, setCompanyName, setJobs, setRooms, setSceneLanguage, setTheme, setVisits, signIcon, toolColor } from "./office.js";
import { shade } from "./pixel.js";
import { CATEGORIES, THEMES, type ThemeCustom } from "./themes.js";

export interface Settings {
  uiLanguage: "auto" | "tr" | "en";
  aiSource: "subscription" | "none";
  aiTool: string;
  autoPlace: boolean;
  autoStart: boolean;
  archive: boolean;
  vaultPath: string;
  companyName?: string;
  notify: boolean;
  updates: boolean;
  autoTitles?: boolean;
  onboarded: boolean;
  connected: boolean;
  seen: Record<string, string>;
  roomsNotice?: boolean;
  appearance: "system" | "light" | "dark";
  theme: string;
  themeCustom: ThemeCustom;
}

export interface Peek {
  title?: string;
  folder: string;
  startedAt?: string;
  lastAt?: string;
  userMessages: number;
  first?: string;
  recent: string[];
  reply?: string;
  suggest: string[];
}

export interface Recent {
  key: string;
  label: string;
  tool: string;
  memberId: string;
  memberName: string;
  placedBy: string;
  placedAt: string;
}

export interface View {
  /** Every office, when there is more than one. */
  offices?: OfficeTab[];
  version: string;
  ready: boolean;
  onboarded: boolean;
  lang: "tr" | "en";
  office?: OfficeState;
  found: { tool: string; conversations: number; first?: string; last?: string }[];
  settings: Settings;
  tools: { id: string; label: string; canStart: boolean; kind: "cli" | "app" }[];
  missing: { label: string; site: string }[];
  toolNames: Record<string, string>;
  traits: Trait[];
  maxTraits: number;
  agentTools: string[];
  agentCapable: string[];
  installed: Record<string, { tool: string; file: string; state: "installed" | "taken" | "failed" }>;
  ai: string[];
  aiFound: string[];
  leftOut: number;
  recent: Recent[];
  rooms?: Room[];
  floor?: Floor;
  visits?: Visit[];
  /** The manager's jobs, newest last. */
  jobs?: Job[];
  busy?: string;
  error?: string;
  /** A newer version that can be installed. */
  update?: string;
  health?: Health;
}

/** Work the crew's manager asked someone to do. It waits for the person to start it. */
export interface Job {
  id: string; at: string; from: string; to: string; task: string; folder?: string; why?: string;
  state: "asked" | "running" | "ended" | "refused" | "withdrawn" | "stopping" | "stopped" | "failed" | "done" | "stuck";
  key?: string; updated: string; note?: string;
}

/** People in one room share their work; a member in none of them is in the common area. */
export interface Room { id: string; name: string; locked?: boolean }
/**
 * One trip an AI made: a look into a room that is not its own, or a question put to the colleague `to`. A
 * question comes as two lines with one `id`: the arrival, then the one with `answer` or `failed`.
 */
export interface Visit {
  at: string; from?: string; fromName?: string; fromOffice?: string; fromRoom?: string; room?: string; session?: string; query?: string; read?: string; found?: string[]; notes?: boolean; why?: string;
  id?: string; to?: string; ask?: string; answer?: string; failed?: string;
}

/** Things that are quietly not working: a tool that cannot be read, a crew file from a newer version, a dead connection. */
export interface Health {
  crewSkipped: number;
  crewError?: string | null;
  tools: { tool: string; kind: "failed" | "partial" | "vanished"; detail?: string; count?: number }[];
  mcp?: ConnCheck | null;
}
export interface ConnCheck {
  at: string;
  server: { ok: boolean; tools?: number; members?: number; ms?: number; error?: string };
  tools: { tool: string; registered: boolean; current: boolean }[];
}
/** What a member's last seven days took, from the tools' own history. */
export interface Usage { conversations: number; messages: number; tokens?: number; tokensUnknown: number; models: string[] }
type Mem = MemberView & { idleDays?: number; usage?: Usage };

type Fn<A extends unknown[] = unknown[], R = unknown> = (...a: A) => Promise<R>;
export interface Trait { id: string; name: { tr: string; en: string }; blurb: { tr: string; en: string }; sign: string; clashes: string[] }
export interface Persona { traits: string[]; custom?: string }
export interface ProjectFolder { path: string; label: string; conversations: number; on: boolean; others: string[] }
export interface Api {
  get: Fn<[], View>;
  onboardBuild: Fn<["ai" | "folders", string?], { members: number; mode: string }>;
  onboardFinish: Fn<[]>;
  sort: Fn<[], { newMembers: number; assigned: number; mode: string }>;
  updateMember: Fn<[string, { name?: string; role?: string; summary?: string }]>;
  mergeMember: Fn<[string, string]>;
  removeMember: Fn<[string]>;
  moveSession: Fn<[string, string], { memberId?: string }>;
  hideSession: Fn<[string, boolean?]>;
  termNew: Fn<[string | undefined, string, number, number, string?], { key: string; pasted?: boolean }>;
  leadAdd: Fn<[], string>;
  jobStart: Fn<[string, number, number], { key: string; pasted?: boolean }>;
  jobRefuse: Fn<[string]>;
  jobStop: Fn<[string]>;
  connect: Fn<[boolean], { tool: string; ok: boolean }[]>;
  connectTest: Fn<[], ConnCheck>;
  current: Fn<[string], { key: string; elsewhere: boolean }>;
  open: Fn<[string], { action: "focused" | "resumed" | "app"; app?: string; tab?: string; front?: boolean; tool: string; brief?: "sent" | "open" | "cannot" }>;
  ack: Fn<[string]>;
  deskAck: Fn<[string[]]>;
  peek: Fn<[string], Peek | undefined>;
  openSession: Fn<[string], { action: "focused" | "resumed" | "app"; app?: string; tab?: string; front?: boolean; tool: string }>;
  start: Fn<[string, string], { withRules: boolean; pasted: boolean }>;
  openSite: Fn<[string]>;
  openLink: Fn<[string]>;
  handoff: Fn<[string], { path: string; title: string; note: string; fromTool: string; cwd?: string }>;
  startHandoff: Fn<[string, string, string | undefined, string | undefined]>;
  rulesDraft: Fn<[string], { rules: string[]; notes: string; tool?: string }>;
  rulesSave: Fn<[string, { rules: string[]; notes: string; tool?: string; persona?: Persona }]>;
  rulesRemove: Fn<[string]>;
  suggestTool: Fn<[string], string | undefined>;
  setTool: Fn<[string, string]>;
  setPersona: Fn<[string, Persona]>;
  folders: Fn<[string], ProjectFolder[]>;
  setFolders: Fn<[string, string[]]>;
  workFolders: Fn<[string], string[]>;
  setWorkFolders: Fn<[string, string[]]>;
  addRoom: Fn<[string], { roomId: string }>;
  renameRoom: Fn<[string, string]>;
  removeRoom: Fn<[string]>;
  lockRoom: Fn<[string, boolean]>;
  seatMember: Fn<[string, string?]>;
  saveFloor: Fn<[Floor | null]>;
  roomNotes: Fn<[string]>;
  setSettings: Fn<[Partial<Settings>]>;
  reset: Fn<[]>;
  openData: Fn<[]>;
  remoteGet: Fn<[], RemoteInfo>;
  remoteSet: Fn<[Partial<RemoteInfo["config"]>], RemoteInfo>;
  remotePair: Fn<[], RemotePairing>;
  remoteRevoke: Fn<[string], RemoteInfo>;
  remoteOpen: Fn<[]>;
  remoteSetPin: Fn<[string], RemoteInfo>;
  updateInstall: Fn<[]>;
  updateCheck: Fn<[], { version: string | null }>;
  deskRename: Fn<[string, string], boolean>;
  openArchive: Fn<[]>;
  openObsidian: Fn<[]>;
  addMember: Fn<[string, string, string?], { id: string }>;
  moveMember: Fn<[string, string]>;
  addOffice: Fn<[string], { officeId: string }>;
  previewBuild: Fn<[string[]], { folders: [string, number][]; losing: [string, number][]; sessions: string[] }>;
  buildOffice: Fn<[string[]]>;
  switchOffice: Fn<[string]>;
  renameOffice: Fn<[string, string]>;
  openOffice: Fn<[string, boolean]>;
  removeOffice: Fn<[string]>;
  deskList: Fn<[], DeskRow[]>;
  deskRead: Fn<[string, boolean?, number?], DeskTalk>;
  deskPicture: Fn<[string], string | null>;
  deskReveal: Fn<[string]>;
  term: TermApi & {
    popout?: Fn<[string, string, string]>;
    popin?: Fn<[string]>;
    popped?: Fn<[], string[]>;
    onPopped?(fn: (keys: string[]) => void): void;
  };
  onClose(fn: () => Promise<boolean>): void;
  onUpdate(fn: (v: View) => void): void;
  onSelect(fn: (id: string) => void): void;
}

const api: Api = (window as unknown as { crewroom?: Api }).crewroom ?? demoApi();

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const canvas = $<HTMLCanvasElement>("office");
const panel = $("panel");
const modal = $("modal");
/** The person card shown over the desk, so looking at someone never leaves the conversation list. */
const personOver = $("personOver");
const overCard = $("personOverCard");
const ctx = canvas.getContext("2d")!;
const low = document.createElement("canvas");
const lctx = low.getContext("2d")!;

// ---------- state ----------

let view: View | undefined;
let mode: "home" | "person" | "settings" | "visitor" | "theme" = "home";
/** The AI tool picked on the sorting step of the first run. */
let obTool = "";
let visitorKey: string | undefined;
/** Walk-in details, fetched when their page opens. null while loading. */
const peeks = new Map<string, Peek | null>();
let selected: string | undefined;
let hits: Hit[] = [];
let obStep: 1 | 2 | 3 = 1;
let chooser: string | undefined;
let editing = false;
let merging = false;
let moreOpen = false;
/** The room whose name is being changed on the office page. */
let roomEditing: string | undefined;
let startOpen = false;
/** Project folders per agent, fetched when the person opens that part of the page. */
const folderInfo = new Map<string, ProjectFolder[] | null>();
/** Folders assigned to each member (null while loading). */
const workInfo = new Map<string, string[] | null>();
let rulesDraft: { memberId: string; rules: string; notes: string; tool?: string; traits: string[]; custom: string } | undefined;
let handoff: { memberId: string; path: string; title: string; note: string; cwd?: string } | undefined;
let lastHtml = "";
let lastModal = "";
/** The person whose card is open over the desk; the office page behind keeps its own mode. */
let overPerson: string | undefined;
let lastOverHtml = "";
let lastOverPage = "";

const esc = (s: unknown) => String(s ?? "").replace(/[&<>"']/g, (ch) => `&#${ch.charCodeAt(0)};`);
const members = () => view?.office?.members ?? [];
const memberById = (id?: string) => members().find((m) => m.id === id);
const roomsNow = () => view?.rooms ?? [];
/** The locked room a member sits in; their work opens up when they leave the crew. */
const lockedRoomOf = (m: unknown) => roomsNow().find((r) => r.locked && r.id === (m as { room?: string }).room);
const roomIdOf = (m: MemberView) => {
  const r = (m as unknown as { room?: string }).room;
  return roomsNow().some((x) => x.id === r) ? r : undefined;
};
const chatTitle = (key: string) => {
  for (const m of members()) for (const s of m.sessions) if (`${s.tool}:${s.id}` === key) return s.label ?? s.title;
  return undefined;
};

function toast(text: string): void {
  const el = $("toast");
  el.textContent = text;
  el.hidden = false;
  window.clearTimeout(Number(el.dataset.timer));
  el.dataset.timer = String(window.setTimeout(() => (el.hidden = true), 4000));
}

/** Whether the box of the last confirmation that had one was ticked. */
let askChecked = false;
/** The tools that keep each conversation in files of its own, so one can be deleted from them. */
const OWN_FILES = ["claude-code", "codex"];

/** Asks, then takes a conversation out of Crewroom; with the box ticked, out of its tool as well. */
function removeTalk(key: string): void {
  const tool = key.split(":")[0]!;
  const extra = OWN_FILES.includes(tool) ? t("deleteOriginal", { tool: toolName(tool) }) : undefined;
  void ask(t("deleteConfirm"), t("delete"), extra).then((ok) => {
    if (!ok) return;
    const original = !!extra && askChecked;
    void act(() => api.hideSession(key, original)).then(() => {
      if (original) toast(t("deletedOriginal"));
      desk.update();
    });
  });
}

/** What was typed in the last dialog that had a field, and who was ticked in its list. */
let askText = "";
let askPicked: string[] = [];

/** A confirmation in the app's own style, instead of the system dialog. Resolves true on the confirm button. `check` adds a box to tick, `text` a field to type in. */
function ask(message: string, okLabel: string, check?: string, text?: string, picks?: { title: string; list: [string, string][] }): Promise<boolean> {
  return new Promise((resolve) => {
    const back = document.createElement("div");
    back.className = "askback";
    back.innerHTML = `<div class="askbox" role="alertdialog" aria-modal="true"><p>${esc(message)}</p>${text === undefined ? "" : `<input type="text" id="askText" maxlength="40" value="${esc(text)}" spellcheck="false"/>`}${picks?.list.length ? `<p class="small muted">${esc(picks.title)}</p><div class="askpicks">${picks.list.map(([id, label]) => `<label class="askcheck"><input type="checkbox" data-pick="${esc(id)}"/> <span>${esc(label)}</span></label>`).join("")}</div>` : ""}${check ? `<label class="askcheck"><input type="checkbox" id="askCheck"/> <span>${esc(check)}</span></label>` : ""}<div class="askbtns"><button class="btn small secondary" data-r="0">${esc(t("rulesCancel"))}</button><button class="btn small danger" data-r="1">${esc(okLabel)}</button></div></div>`;
    const done = (r: boolean) => {
      askChecked = !!back.querySelector<HTMLInputElement>("#askCheck")?.checked;
      askText = back.querySelector<HTMLInputElement>("#askText")?.value.trim() ?? "";
      askPicked = [...back.querySelectorAll<HTMLInputElement>("[data-pick]:checked")].map((x) => x.dataset.pick!);
      document.removeEventListener("keydown", onKey, true);
      back.remove();
      resolve(r);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        done(false);
      }
    };
    back.addEventListener("click", (e) => {
      const r = (e.target as HTMLElement).closest<HTMLElement>("[data-r]")?.dataset.r;
      if (r) done(r === "1");
      else if (e.target === back) done(false);
    });
    document.addEventListener("keydown", onKey, true);
    document.body.appendChild(back);
    const field = back.querySelector<HTMLInputElement>("#askText");
    if (field) field.onkeydown = (e) => void (e.key === "Enter" && done(true));
    (field ?? back.querySelector<HTMLElement>('[data-r="0"]'))?.focus();
  });
}

/** Turns errors into plain sentences. */
function explain(e: unknown): string {
  const msg = (e instanceof Error ? e.message : String(e)).replace(/^Error invoking remote method '[^']+': (Error: )?/, "");
  if (msg === "no-ai") return t("errNoAi");
  if (msg === "office-occupied") return t("errOfficeOccupied");
  if (msg === "office-unreadable") return t("errOfficeUnreadable");
  if (msg === "move-busy") return t("errMoveBusy");
  if (msg === "nothing-built") return t("errNothingBuilt");
  if (msg === "lead-busy") return t("errLeadBusy");
  if (msg === "office-helper") return t("errOfficeHelper");
  if (msg === "zcode-only") return t("errZcode");
  if (msg === "busy") return t("errBusy");
  if (msg === "no-tool") return t("errNoTool");
  if (msg === "lead-private") return t("errLeadPrivate");
  if (msg === "the worker's room was locked after the job was handed out") return t("errRoomLocked");
  if (msg.startsWith("not-a-folder:")) return t("errNotFolder", { path: msg.slice(13) });
  if (msg.startsWith("too-broad:")) return t("errTooBroad", { path: msg.slice(10) });
  if (msg.startsWith("not-installed:")) return t("errToolMissing", { tool: msg.slice(14) });
  if (msg === "bound") return t("errBound");
  if (msg.startsWith("no-agents:")) return t("errNoAgents", { tool: msg.slice(10) });
  if (msg.startsWith("other-ai:")) return t("errOtherAi", { tool: toolLabel(msg.slice(9)) });
  if (msg === "merge-agent") return t("errMergeAgent");
  if (msg === "still-reading") return t("errStillReading");
  if (msg === "cannot-resume") return t("errCannotResume");
  if (msg === "gone") return t("errGone");
  if (msg === "term-closed") return t("deskEnded");
  if (msg === "open-elsewhere") return t("deskElsewhere");
  if (msg === "open-here") return t("errOpenHere");
  if (msg === "not-terminal") return t("errNotTerminal");
  if (msg === "lead-exists") return t("errLeadExists");
  if (msg === "job-not-waiting" || msg === "unknown-job" || msg.startsWith("job-is-")) return t("errJobGone");
  if (msg.startsWith("no-prompt:")) return t("errNoPrompt", { tool: msg.slice(10) });
  if (msg === "close-first") return t("errCloseFirst");
  if (msg === "cannot-delete-original") return t("errNoOriginal");
  if (msg.startsWith("original-stays:")) return t("errOriginalStays");
  if (msg.startsWith("no-own-chat:")) return t("errNoOwnChat", { tool: msg.slice(12) });
  if (/not on this computer|on disk any more/i.test(msg)) return t("errGone");
  return msg;
}

async function act<R>(fn: () => Promise<R>): Promise<R | undefined> {
  try {
    return await fn();
  } catch (e) {
    toast(explain(e));
    return undefined;
  }
}

// ---------- desk ----------

/** Continues a conversation in its own tool and says what happened. */
function resumeSession(key: string): void {
  void act(() => api.openSession(key)).then((r) => {
    if (!r) return;
    if (r.action === "resumed") return toast(t("resumed", { tool: toolName(r.tool) }));
    if (r.action === "app") return toast(t("openedApp", { app: r.app ?? toolName(r.tool) }));
    const app = appName(r.app);
    toast(r.front === false ? t("focusedBack", { app }) : t("focused", { app, tab: r.tab ? ` · ${r.tab}` : "" }));
  });
}

const desk = initDesk({
  list: () => api.deskList(),
  read: (key, all, latest) => api.deskRead(key, all, latest),
  members,
  ready: () => !!view?.ready && view.onboarded,
  explain,
  toast,
  term: api.term,
  picture: (path) => api.deskPicture(path),
  ack: (keys) => api.deskAck(keys),
  reveal: (path) => void act(() => api.deskReveal(path)),
  resume: resumeSession,
  tools: (memberId) => {
    const cli = (view?.tools ?? []).filter((tl) => tl.kind === "cli" && tl.id !== "ollama");
    const own = memberId ? members().find((m) => m.id === memberId)?.profile?.tool : undefined;
    // An agent works in the AI it was hired for.
    return own && view?.agentCapable.includes(own) ? cli.filter((tl) => tl.id === own) : cli;
  },
  newTerm: (memberId, tool, cols, rows, cwd) => api.termNew(memberId, tool, cols, rows, cwd),
  jobStart: (id, cols, rows) => api.jobStart(id, cols, rows),
  openLink: (url) => void act(() => api.openLink(url)),
  folders: (memberId) => api.folders(memberId),
  remove: removeTalk,
  rename: (key, title) => api.deskRename(key, title),
  move: (key, to) => {
    void act(() => api.moveSession(key, to)).then((r) => {
      if (r?.memberId && to === "new") openPerson(r.memberId);
      desk.update();
    });
  },
  moveOptions: (key, current) => {
    const tool = key.split(":")[0];
    return members().filter((m) => m.id !== current && takes(m, tool)).map((m) => ({ id: m.id, name: m.name, role: m.role }));
  },
  sort: () => {
    void act(() => api.sort()).then((r) => {
      if (r) toast(t("sortedDone", { n: r.assigned }));
      desk.update();
    });
  },
  pending: () => view?.office?.pendingCount ?? 0,
  openPerson: (id) => openPerson(id),
  // The same handoff as on the person's page: the desk steps aside so its note can be written there.
  handoff: (id) => {
    desk.close();
    selected = id;
    mode = "person";
    void act(() => api.handoff(id)).then((r) => {
      if (r) handoff = { memberId: id, path: r.path, title: r.title, note: r.note, cwd: r.cwd };
      render(true);
    });
    render(true);
  },
  popout: api.term.popout ? (key, title) => void act(() => api.term.popout!(key, title, lang())) : undefined,
  popin: api.term.popin ? (key) => void act(() => api.term.popin!(key)) : undefined,
  onPopped: api.term.onPopped
    ? (fn) => {
        api.term.onPopped!(fn);
        void api.term.popped?.().then(fn, () => undefined);
      }
    : undefined,
  onToggle: () => {
    renderTop();
    // The office was hidden while the desk was up; measure it again now that it is back.
    if (!desk.isOpen()) {
      closeOver();
      resize();
    }
  },
});

// ---------- office canvas ----------

let scale = SCALE;
/** Device pixels per scene pixel: a whole number, so every scene pixel is the same size and nothing drifts. */
let ps = SCALE;
let sizing = false;

/** Largest whole-number scale at which every desk fits, so pixels stay crisp. */
function resize(): void {
  if (sizing) return;
  sizing = true;
  try {
    const wrap = $("officeWrap");
    const dpr = window.devicePixelRatio || 1;
    const all = view?.onboarded ? members() : [];
    const width = wrap.clientWidth, height = wrap.clientHeight;
    if (width < 1 || height < 1) return;
    // Big windows get bigger pixels; small ones fall back to 2 and scroll if the desks still do not fit.
    scale = 2;
    const wide = sceneWidth();
    for (const s of [SCALE + 3, SCALE + 2, SCALE + 1, SCALE]) {
      if (width / s >= Math.max(240, wide) && sceneHeight(Math.floor(width / s), all) <= Math.floor(height / s)) {
        scale = s;
        break;
      }
    }
    ps = Math.max(1, Math.round(scale * dpr));
    const cw = Math.max(Math.round(width * dpr), wide * ps);
    canvas.style.width = wide * ps > Math.round(width * dpr) ? `${cw / dpr}px` : "";
    wrap.style.overflowX = canvas.style.width ? "auto" : "";
    const need = sceneHeight(Math.ceil(cw / ps), all) * ps;
    const ch = Math.max(Math.round(height * dpr), need);
    canvas.style.height = `${ch / dpr}px`;
    canvas.width = cw;
    canvas.height = ch;
    // The scene covers the whole canvas; the last partial pixel is cropped instead of stretched.
    low.width = Math.max(160, Math.ceil(cw / ps));
    low.height = Math.max(120, Math.ceil(ch / ps));
  } finally {
    sizing = false;
  }
}

function frame(time_: number): void {
  if (desk.isOpen()) {
    setTimeout(() => requestAnimationFrame(frame), 400);
    return;
  }
  const res = draw(lctx, low.width, low.height, view?.onboarded ? view.office : undefined, mode === "person" ? selected : undefined, time_, true);
  hits = res.hits;
  const sx = ps, sy = ps;
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(low, 0, 0, low.width * ps, low.height * ps);
  const dpr = window.devicePixelRatio || 1;
  ctx.textAlign = "center";
  ctx.font = `${10 * dpr}px "Cascadia Mono", Consolas, ui-monospace, monospace`;
  for (const l of res.labels) {
    const x = l.x * sx, y = l.y * sy;
    const max = l.maxW * sx - 8 * dpr;
    let role = l.text;
    while (role.length > 4 && ctx.measureText(role).width > max) role = role.slice(0, -2) + "…";
    const w = ctx.measureText(role).width;
    ctx.fillStyle = "rgba(43,30,30,0.72)";
    ctx.fillRect(x - w / 2 - 4 * dpr, y, w + 8 * dpr, 14 * dpr);
    ctx.fillStyle = "#fffbe6";
    ctx.fillText(role, x, y + 10.5 * dpr);
    if (l.sub) {
      let name = l.sub.text;
      while (name.length > 4 && ctx.measureText(name).width > max) name = name.slice(0, -2) + "…";
      const nw = ctx.measureText(name).width;
      const y2 = y + 15 * dpr;
      ctx.fillStyle = l.sub.color;
      ctx.fillRect(x - nw / 2 - 4 * dpr, y2, nw + 8 * dpr, 14 * dpr);
      ctx.fillStyle = "#ffffff";
      ctx.fillText(name, x, y2 + 10.5 * dpr);
    }
  }
  setTimeout(() => requestAnimationFrame(frame), 80);
}

/** A point of the window in scene pixels. */
function scenePoint(e: MouseEvent): [number, number] {
  const r = canvas.getBoundingClientRect();
  const k = canvas.width / r.width / ps;
  return [(e.clientX - r.left) * k, (e.clientY - r.top) * k];
}

// Press on a desk or a piece and move: it comes along. A press that does not move stays an ordinary click.
let press: { key: string; x: number; y: number; cx: number; cy: number; moved: boolean } | undefined;
let justDragged = false;
// A press on bare floor moves the view instead, when the office is bigger than the window.
let pan: { cx: number; cy: number; left: number; top: number; moved: boolean } | undefined;
canvas.addEventListener("pointerdown", (e) => {
  justDragged = false;
  const [x, y] = scenePoint(e);
  if (e.button === 0 && editor.down(x, y)) {
    justDragged = true;
    press = undefined;
    canvas.setPointerCapture?.(e.pointerId);
    return;
  }
  const key = e.button === 0 && view?.onboarded ? grab(x, y) : undefined;
  press = key ? { key, x, y, cx: e.clientX, cy: e.clientY, moved: false } : undefined;
  const wrap = $("officeWrap");
  pan = !key && e.button === 0 ? { cx: e.clientX, cy: e.clientY, left: wrap.scrollLeft, top: wrap.scrollTop, moved: false } : undefined;
});
canvas.addEventListener("pointermove", (e) => {
  const pulling = editor.move(...scenePoint(e));
  if (pulling) {
    canvas.style.cursor = pulling;
    return;
  }
  if (pan) {
    // A button let go outside the window ends the move.
    if (e.buttons === 0 && e.isTrusted) return void (pan = undefined);
    if (!pan.moved && Math.hypot(e.clientX - pan.cx, e.clientY - pan.cy) < 5) return;
    if (!pan.moved) canvas.setPointerCapture?.(e.pointerId);
    pan.moved = true;
    canvas.style.cursor = "grabbing";
    $("officeWrap").scrollTo(pan.left + pan.cx - e.clientX, pan.top + pan.cy - e.clientY);
    return;
  }
  if (!press || (!press.moved && Math.hypot(e.clientX - press.cx, e.clientY - press.cy) < 5)) return;
  if (!press.moved) canvas.setPointerCapture?.(e.pointerId);
  press.moved = true;
  canvas.style.cursor = "grabbing";
  const [x, y] = scenePoint(e);
  drag(press.key, x - press.x, y - press.y);
});
// With nothing to scroll down to, the wheel goes sideways.
$("officeWrap").addEventListener("wheel", (e) => {
  const wrap = $("officeWrap");
  if (wrap.scrollHeight > wrap.clientHeight + 1 || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
  e.preventDefault();
  wrap.scrollLeft += e.deltaY;
}, { passive: false });
function release(cancelled: boolean): void {
  if (pan?.moved) {
    justDragged = true;
    canvas.style.cursor = "";
  }
  pan = undefined;
  if (!press?.moved) return void (press = undefined);
  press = undefined;
  justDragged = true;
  canvas.style.cursor = "";
  if (cancelled) return cancelDrag();
  const before = editFloor();
  const next = drop();
  const seat = takeSeat();
  if (!seat) return keep(next, before);
  // Put down in another room: the seat changes too, after the same questions as from the member's page.
  const moved = { id: seat.id, from: roomIdOf(memberById(seat.id)!), to: seat.room };
  seatIn(seat.id, seat.room, () => keep(next, before, moved), () => {
    setFloor(before);
    resize();
  });
}
function keep(floor: Floor | undefined, before?: Floor, seat?: Seated): void {
  if (!floor) return;
  if (editor.active()) return editor.moved(floor, before ?? floor, seat);
  if (view) view.floor = floor;
  resize();
  void act(() => api.saveFloor(floor));
}
/** Moves a member to a room or the common area, asking first when a lock is crossed. */
function seatIn(id: string, roomId: string | undefined, done: () => void, refused: () => void): void {
  const who = memberById(id);
  const room = roomsNow().find((r) => r.id === roomId);
  const seat = () => {
    done();
    void act(() => api.seatMember(id, room?.id)).then((r) => r !== undefined && who && toast(room ? t("seated", { name: who.name, room: room.name }) : t("seatedCommon", { name: who.name })));
  };
  // Leaving a lock opens the member's work to everyone; going behind one closes it.
  const lock = who && lockedRoomOf(who);
  const words = !who || lock?.id === room?.id ? "" : lock ? t("lockedMoveConfirm", { name: who.name, room: lock.name }) : room?.locked ? t("lockedEnterConfirm", { name: who.name, room: room.name }) : "";
  if (words) void ask(words, t("seatMove")).then((ok) => (ok ? seat() : refused()));
  else seat();
}
canvas.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  const before = editFloor();
  if (view?.onboarded) keep(turnDesk(...scenePoint(e)), before);
});
canvas.addEventListener("pointerup", (e) => {
  editor.up(...scenePoint(e));
  release(false);
});
canvas.addEventListener("pointercancel", () => release(true));

const editor = createEditor({
  wrap: $("officeWrap"),
  rooms: () => roomsNow(),
  addRoom: (name) => act(() => api.addRoom(name)).then((r) => r?.roomId),
  save: (floor) => {
    if (view) view.floor = floor ?? undefined;
    setFloor(floor ?? undefined);
    resize();
    void act(() => api.saveFloor(floor));
  },
  refresh: () => {
    resize();
    // The warnings in the toolbar come from the drawing, so read them once it is done.
    window.setTimeout(() => editor.refresh(), 200);
  },
  ask: (message, ok) => ask(message, ok),
  seats: () => Object.fromEntries(members().map((m) => [m.id, roomIdOf(m)])),
  // Undo and Cancel ask before crossing a lock, like any other move.
  seat: (id, room) => seatIn(id, room, () => undefined, () => undefined),
});

canvas.addEventListener("click", (e) => {
  if (justDragged) return void (justDragged = false);
  const [x, y] = scenePoint(e);
  const hit = [...hits].reverse().find((h) => x >= h.x && x < h.x + h.w && y >= h.y && y < h.y + h.h);
  if (hit?.kind === "member") openPerson(hit.id);
  else if (hit?.kind === "visitor") {
    mode = "visitor";
    visitorKey = hit.id;
    render(true);
  } else if (mode !== "settings") {
    mode = "home";
    render(true);
  }
});

function openPerson(id: string): void {
  if (selected !== id) {
    editing = merging = moreOpen = startOpen = false;
    chooser = undefined;
    if (rulesDraft?.memberId !== id) rulesDraft = undefined;
    if (handoff?.memberId !== id) handoff = undefined;
  }
  selected = id;
  // From the desk the card opens over it: the conversation list stays where it was, and going back
  // returns to the same conversation.
  if (desk.isOpen()) {
    overPerson = id;
    lastOverHtml = "";
    personOver.hidden = false;
    renderOver(true);
    return;
  }
  mode = "person";
  render(true);
}

/** Puts the person card away and returns to the desk underneath. */
function closeOver(): void {
  if (!overPerson) return;
  overPerson = undefined;
  personOver.hidden = true;
  overCard.innerHTML = "";
  lastOverHtml = "";
  editing = merging = moreOpen = startOpen = false;
  chooser = undefined;
  rulesDraft = undefined;
  handoff = undefined;
  selected = undefined;
}

/** Draws the person card over the desk: the same page the office shows, with the same guards. */
function renderOver(force = false): void {
  if (!overPerson || !view?.ready) return;
  const m = memberById(overPerson);
  if (!m) return closeOver();
  const focusIn = personOver.contains(document.activeElement) && /INPUT|TEXTAREA|SELECT/.test(document.activeElement?.tagName ?? "");
  if (!force && (editing || focusIn)) return;
  const html = personHtml(m);
  if (!force && html === lastOverHtml) return;
  lastOverHtml = html;
  // A new card starts at the top; the same card keeps its place while it refreshes.
  const page = `over|${overPerson}`;
  const scroll = page === lastOverPage ? overCard.scrollTop : 0;
  lastOverPage = page;
  overCard.innerHTML = html;
  overCard.scrollTop = scroll;
  paintPortraits(personOver);
}

// ---------- loading screen ----------

const loadCanvas = $<HTMLCanvasElement>("loadCanvas");
const loadCtx = loadCanvas.getContext("2d")!;
let loadingOn = false;

function loadingLine(time_: number): string {
  return `${t("loading").replace(/[….]+$/, "")}${".".repeat(1 + (Math.floor(time_ / 400) % 3))}`;
}

/** Runs the waiting animation until the first view arrives. */
function startLoading(): void {
  if (loadingOn) return;
  loadingOn = true;
  const tick = (time_: number): void => {
    if ($("loading").hidden) {
      loadingOn = false;
      return;
    }
    drawLoading(loadCtx, time_);
    $("loadText").textContent = loadingLine(time_);
    setTimeout(() => requestAnimationFrame(tick), 60);
  };
  requestAnimationFrame(tick);
}

// ---------- top bar ----------

function renderTop(): void {
  const o = view?.office;
  // In the office the bar counts people; at the desk it counts conversations, like the list under it.
  const atDesk = desk.isOpen();
  const deskN = atDesk ? desk.counts() : {};
  const n = (p: string) => (atDesk ? deskN[p] ?? 0 : members().filter((m) => m.activity.presence === p).length);
  const count = (p: string, key: Parameters<typeof t>[0], hot = false) => {
    const full = t(key, { n: n(p) });
    return `<span class="cnt ${hot && n(p) ? "hot" : ""}" title="${esc(full)}"><span class="dot ${p}"></span><span class="full">${esc(full)}</span><b class="short">${n(p)}</b></span>`;
  };
  $("counts").innerHTML =
    o && view?.onboarded
      ? `${atDesk && !n("working") ? "" : count("working", "countWorking")}${atDesk && !n("waiting") ? "" : count("waiting", "countWaiting", true)}${n("done") ? count("done", "countDone") : ""}${atDesk ? "" : count("off", "countResting")}`
      : "";
  const busy = $("busy");
  busy.hidden = !view?.busy;
  busy.textContent = view?.busy ? `${busyText(view.busy)}…` : "";
  // The desk has its own button at the top of its list.
  $("newTalkBtn").hidden = atDesk || !view?.ready || !view.onboarded;
  $("newTalkBtn").textContent = `+ ${t("deskNew")}`;
  $("newTalkBtn").title = `${t("deskNewHint")} (Ctrl+N)`;
  $("settingsBtn").textContent = t("settings");
  $("themeBtn").textContent = t("themeBtn");
  $("views").hidden = !view?.ready || !view.onboarded;
  $("viewOffice").textContent = t("viewOffice");
  $("viewDesk").textContent = t("viewDesk");
  $("viewDesk").title = t("viewDeskHint");
  $("viewOffice").classList.toggle("on", !desk.isOpen());
  $("viewDesk").classList.toggle("on", desk.isOpen());
  $("offices").hidden = !view?.ready || !view.onboarded;
  officeTabs($("offices"), view?.offices ?? [], view?.settings.companyName ?? "", officeActions);
  $("themeBtn").hidden = !view?.onboarded;
  $("settingsBtn").hidden = !view?.onboarded;
  $("version").textContent = view?.version ? `v${view.version}` : "";
  $("loadText").textContent = loadingLine(0);
  $("loading").hidden = !!view?.ready;
  if (!view?.ready) startLoading();
}

/** Another office is another crew: nothing opened in the one left stays on screen. */
function intoOffice(change: () => Promise<unknown>): void {
  mode = "home";
  selected = undefined;
  visitorKey = undefined;
  overPerson = undefined;
  handoff = undefined;
  rulesDraft = undefined;
  roomEditing = undefined;
  workInfo.clear();
  folderInfo.clear();
  peeks.clear();
  void act(change).then(() => {
    desk.update();
    render(true);
  });
}

/** Moves someone to another office, asking first when more people will be able to see their work. */
function moveTo(id: string, office: string): void {
  const m = memberById(id);
  const to = view?.offices?.find((o) => o.id === office);
  if (!m || !to) return;
  const here = view?.offices?.find((o) => o.current);
  const warn = lockedRoomOf(m) ? t("moveFromLocked") : to.open && !here?.open ? t("moveToOpen", { name: m.name }) : "";
  void (warn ? ask(warn, t("moveDo")) : Promise.resolve(true)).then((ok) => {
    if (!ok) return;
    void act(() => api.moveMember(id, office)).then((r) => {
      if (r === undefined) return;
      toast(t("moved", { name: m.name }));
      mode = "home";
      selected = undefined;
      render(true);
    });
  });
}

/** Builds this office from the conversations of chosen folders, after saying who would lose how many. */
async function buildFromHistory(): Promise<void> {
  const all = await act(() => api.previewBuild([]));
  if (!all) return;
  if (!all.folders.length) return toast(t("buildNone"));
  const list = all.folders.map(([f, n]): [string, string] => [f, `${f} (${n})`]);
  if (!(await ask(t("buildPick"), t("buildNext"), undefined, undefined, { title: "", list }))) return;
  const folders = [...askPicked];
  if (!folders.length) return;
  const p = await act(() => api.previewBuild(folders));
  if (!p) return;
  const losing = p.losing.map(([name, n]) => `${name} ${n}`).join(", ");
  if (!(await ask(t("buildConfirm", { n: p.sessions.length, who: losing || t("buildNobody") }), t("buildGo")))) return;
  void act(() => api.buildOffice(folders)).then((r) => r !== undefined && toast(t("buildDone")));
}

const officeActions = {
  name: (title: string, ok: string, value: string) => ask(title, ok, undefined, value).then((yes) => (yes && askText ? askText : undefined)),
  confirm: (message: string, ok: string) => ask(message, ok),
  add: () => {
    const people: [string, string][] = members().map((m) => [m.id, m.name]);
    const locked = members().filter((m) => lockedRoomOf(m)).map((m) => m.id);
    void ask(t("officeNewTitle"), t("officeCreate"), undefined, "", { title: t("officeNewPeople"), list: people }).then(async (yes) => {
      const name = askText;
      const moving = [...askPicked];
      if (!yes || !name) return;
      if (moving.some((id) => locked.includes(id)) && !(await ask(t("moveFromLocked"), t("moveDo")))) return;
      intoOffice(async () => {
        const made = await api.addOffice(name);
        for (const id of moving) await api.moveMember(id, made.officeId);
      });
    });
  },
  open: (id: string) => intoOffice(() => api.switchOffice(id)),
  rename: (id: string, name: string) => void act(() => api.renameOffice(id, name)),
  letIn: (id: string, open: boolean) => void act(() => api.openOffice(id, open)),
  remove: (id: string) => intoOffice(() => api.removeOffice(id)),
};

$("viewOffice").addEventListener("click", () => desk.close());
$("viewDesk").addEventListener("click", () => desk.open());
$("newTalkBtn").addEventListener("click", () => desk.newTalk());

$("themeBtn").addEventListener("click", () => {
  desk.close();
  mode = mode === "theme" ? "home" : "theme";
  render(true);
});

$("settingsBtn").addEventListener("click", () => {
  desk.close();
  mode = mode === "settings" ? "home" : "settings";
  render(true);
  void watchRemote();
});

// ---------- onboarding ----------

/** The "let your chats read each other" choice of the first run: says what connecting changes and what not connecting means. */
function connectCard(connected: boolean, busy: boolean): string {
  const items = (keys: string[]) => `<ul class="small">${keys.map((k) => `<li>${esc(t(k))}</li>`).join("")}</ul>`;
  return `<div class="card">
    <b>${esc(t("obConnectTitle"))}</b>
    <p class="small"><b>${esc(t("obConnectIf"))}</b></p>${items(["obConnectIf1", "obConnectIf2", "obConnectIf3"])}
    <p class="small"><b>${esc(t("obConnectIfNot"))}</b></p>${items(["obConnectNot1", "obConnectNot2"])}
    <div class="row"><button class="btn small ${connected ? "secondary" : ""}" data-act="obConnect" ${connected || busy ? "disabled" : ""}>${esc(connected ? t("connectIsOn") : t("obConnectGo"))}</button>
      ${connected ? "" : `<span class="small muted">${esc(t("obConnectSkip"))}</span>`}</div>
    ${connected ? connCheckHtml() : ""}
  </div>`;
}

/** The result of the last connection test, in plain lines. Empty until a test has run. */
/** Codex was connected in this run: it still needs the person's one-time approval of the start-up step. */
let codexConnected = false;

function connCheckHtml(): string {
  const c = view?.health?.mcp;
  if (!c) return codexConnected ? `<ul class="small conncheck"><li>${esc(t("connCodexTrust"))}</li></ul>` : "";
  const names = (id: string) => view?.tools.find((tl) => tl.id === id)?.label ?? id;
  const lines = [
    c.server.ok
      ? `<li class="ok">${esc(t("connServerOk", { tools: c.server.tools ?? 0, members: c.server.members ?? 0, ms: c.server.ms ?? 0 }))}</li>`
      : `<li class="bad">${esc(t("connServerBad", { why: c.server.error ?? "" }))}</li>`,
    ...c.tools.map((x) =>
      x.registered
        ? x.current
          ? `<li class="ok">${esc(t("connToolOk", { tool: names(x.tool) }))}</li>`
          : `<li class="bad">${esc(t("connToolOld", { tool: names(x.tool) }))}</li>`
        : `<li class="bad">${esc(t("connToolNo", { tool: names(x.tool) }))}</li>`,
    ),
    ...(codexConnected || c.tools.some((x) => x.tool === "codex" && x.registered) ? [`<li>${esc(t("connCodexTrust"))}</li>`] : []),
  ];
  return `<ul class="small conncheck">${lines.join("")}</ul><p class="small muted">${esc(t("connRestart"))} · ${esc(t("connTestedAt", { when: ago(c.at) }))}</p>`;
}

/** Whether the last test found something wrong, for the warning on the home page. */
function connBroken(): boolean {
  const c = view?.health?.mcp;
  return !!view?.settings.connected && !!c && (!c.server.ok || c.tools.some((x) => !x.registered || !x.current));
}

/** Everything that is quietly not working, said out loud. Empty when all is well. */
let updating = false;

/** What the person's own look for a newer version found: being looked for, none, or why it failed. */
let updateLook: { busy?: boolean; latest?: boolean; error?: string } = {};

/** The button that looks for a newer version now, and what it found. */
function updateCheckHtml(): string {
  const found = view?.update;
  const said = updateLook.busy ? t("updateChecking") : updateLook.error ? t("updateCheckFailed", { why: updateLook.error }) : found ? t("updateTitle", { version: found }) : updateLook.latest ? t("updateLatest", { version: view?.version ?? "" }) : "";
  return `<div class="row"><button class="btn small secondary" data-act="updateCheck" ${updateLook.busy || updating ? "disabled" : ""}>${esc(t("updateCheck"))}</button>${
    found ? `<button class="btn small" data-act="updateInstall" ${updating ? "disabled" : ""}>${esc(t("updateDo"))}</button>` : ""
  }<span class="small muted">${esc(said)}</span></div>`;
}

/** The offer to install a newer version, when one was found. */
function updateHtml(): string {
  const v = view?.update;
  if (!v) return "";
  return `<div class="card intro"><b>${esc(t("updateTitle", { version: v }))}</b>
    <p class="small">${esc(updating ? t("updateBusy") : t("updateWhy"))}</p>
    <button class="btn small" data-act="updateInstall" ${updating ? "disabled" : ""}>${esc(t("updateDo"))}</button></div>`;
}

function healthHtml(): string {
  const h = view?.health;
  if (!h) return "";
  const lines: string[] = [];
  if (h.crewError) lines.push(t("healthCrewError", { why: h.crewError }));
  if (h.crewSkipped) lines.push(t("healthCrewSkipped", { n: h.crewSkipped }));
  for (const x of h.tools) {
    if (x.kind === "failed") lines.push(t("healthFailed", { tool: x.tool, detail: x.detail ?? "" }));
    else if (x.kind === "partial") lines.push(t("healthPartial", { tool: x.tool, n: x.count ?? 0 }));
    else lines.push(t("healthVanished", { tool: x.tool, n: x.count ?? 0 }));
  }
  if (connBroken()) lines.push(t("healthConn"));
  if (!lines.length) return "";
  return `<div class="card alert"><b>${esc(t("healthTitle"))}</b><ul class="small">${lines.map((l) => `<li>${esc(l)}</li>`).join("")}</ul></div>`;
}

/** 1 840 000 becomes "1.8M". */
function compact(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}K`;
  return String(n);
}

/** What the member's last seven days took. Empty for a week without work. */
function usageHtml(m: Mem): string {
  const u = m.usage;
  if (!u || !u.conversations) return "";
  const tokens = u.tokens !== undefined ? t("usageTokens", { n: compact(u.tokens) }) : "";
  const notes = [u.tokens === undefined ? t("usageNoTokens") : u.tokensUnknown ? t("usagePartial", { n: u.tokensUnknown }) : "", u.models.length ? t("usageModels", { list: u.models.join(", ") }) : ""].filter(Boolean);
  return `<div class="card usage"><b>${esc(t("usageTitle"))}</b>
    <div class="small">${esc([t("usageLine", { c: u.conversations, m: u.messages }), tokens].filter(Boolean).join(" · "))}</div>
    ${notes.map((n) => `<div class="small muted">${esc(n)}</div>`).join("")}</div>`;
}

function renderModal(force = false): void {
  const show = !!view?.ready && !view.onboarded;
  modal.hidden = !show;
  if (!show || !view) return;
  let html = "";
  if (obStep === 1) {
    const rows = view.found
      .sort((a, b) => b.conversations - a.conversations)
      .map((f) => `<li><b>${esc(toolName(f.tool))}</b><span>${esc(t("obConversations", { n: f.conversations }))}</span><span class="muted">${f.first ? esc(t("obSince", { d: day(f.first) })) : ""}</span></li>`)
      .join("");
    html = `<div class="step">1 / 3</div><h1>${esc(t("obHello"))}</h1><p class="lead">${esc(t("obPromise"))}</p>
      ${rows ? `<p>${esc(t("obFound"))}</p><ul class="found">${rows}</ul>` : `<p class="card">${esc(t("obNothingFound"))}</p>`}
      <label class="small">${esc(t("obCompany"))}
        <input type="text" id="obCompany" maxlength="24" value="${esc(view.settings.companyName ?? "")}" placeholder="${esc(t("obCompanyHint"))}" spellcheck="false"/></label>
      <p class="small muted">🔒 ${esc(t("obNothingSent"))}</p>
      <div class="actions"><button class="btn big" data-act="obNext">${esc(t("obNext"))}</button></div>`;
  } else if (obStep === 2) {
    const found = view.aiFound;
    html = `<div class="step">2 / 3</div><h1>${esc(t("obSortTitle"))}</h1><p class="lead">${esc(t("obSortWhy"))}</p>
      ${view.busy ? `<div class="card working-card"><span class="spinner"></span>${esc(t("obSorting"))}</div>` : `
      <div class="choices">
        ${found.length
          ? `<div class="choice main"><span class="pill">${esc(t("obRecommended"))}</span>
              <b>${esc(t("obSortAi", { ai: aiName(obTool && found.includes(obTool) ? obTool : found[0]!) }))}</b>
              <span>${esc(t("obSortAiDesc", { ai: aiName(obTool && found.includes(obTool) ? obTool : found[0]!) }))}</span>
              ${found.length > 1 ? `<label class="small">${esc(t("obSortAiPick"))} <select id="obTool">${found.map((id) => `<option value="${esc(id)}" ${id === (obTool || found[0]) ? "selected" : ""}>${esc(aiName(id))}</option>`).join("")}</select></label>` : ""}
              <button class="btn" data-act="obBuild" data-mode="ai">${esc(t("obSortGo"))}</button></div>`
          : `<button class="choice" disabled><b>${esc(t("obSortAi", { ai: "AI" }))}</b><span>${esc(t("obSortAiNone"))}</span></button>`}
        <button class="choice" data-act="obBuild" data-mode="folders">
          <b>${esc(t("obSortFolders"))}</b><span>${esc(t("obSortFoldersDesc"))}</span>
          <span class="btn secondary fake">${esc(t("obSortFoldersGo"))}</span>
        </button>
      </div>`}`;
  } else {
    const list = members();
    const others = (id: string) => list.filter((m) => m.id !== id).map((m) => `<option value="${esc(m.id)}">${esc(m.name)}</option>`).join("");
    const cards = list
      .map((m) => {
        const tools = [...new Set(m.sessions.map((s) => toolName(s.tool)))].join(", ");
        return `<div class="crewcard">
          <img alt="" data-portrait="${esc(m.id)}"/>
          <input class="name" data-rename="${esc(m.id)}" value="${esc(m.name)}" maxlength="30" />
          <div class="role">${esc(m.role)}</div>
          <div class="small muted">${esc(m.summary)}</div>
          <div class="small">${esc(t("obConvTools", { n: m.sessions.length, tools }))}</div>
          <div class="row">
            ${list.length > 1 ? `<select data-merge="${esc(m.id)}"><option value="">${esc(t("obMergeInto"))}</option>${others(m.id)}</select>` : ""}
            <button class="btn small secondary" data-act="obRemove" data-id="${esc(m.id)}">${esc(t("obRemove"))}</button>
          </div></div>`;
      })
      .join("");
    const left = view.leftOut;
    html = `<div class="step">3 / 3</div><h1>${esc(t("obCrewTitle"))}</h1><p class="lead">${esc(list.length ? t("obCrewWhy") : t("obCrewEmpty"))}</p>
      <div class="crewgrid">${cards}</div>
      ${left ? `<p class="small muted">${esc(t("obLeftOut", { n: left }))}</p>` : ""}
      ${view.aiFound.length ? connectCard(view.settings.connected, !!view.busy) : ""}
      <div class="actions"><button class="btn big" data-act="obFinish">${esc(t("obFinish"))}</button></div>`;
  }
  const box = `<div class="modalbox">${html}</div>`;
  if (!force && box === lastModal) return;
  if (!force && modal.contains(document.activeElement) && document.activeElement?.tagName === "INPUT") return;
  lastModal = box;
  modal.innerHTML = box;
  paintPortraits(modal);
}

modal.addEventListener("click", (e) => {
  const el = (e.target as HTMLElement).closest<HTMLElement>("[data-act]");
  if (!el) return;
  switch (el.dataset.act) {
    case "obNext":
      obStep = 2;
      return renderModal(true);
    case "obBuild":
      void act(() => api.onboardBuild(el.dataset.mode as "ai" | "folders", el.dataset.mode === "ai" ? obTool || view?.aiFound[0] : undefined)).then((r) => {
        if (r) {
          obStep = 3;
          renderModal(true);
        }
      });
      return;
    case "obConnect":
      void act(() => api.connect(true)).then((r) => {
        if (!r) return;
        const ok = r.filter((x) => x.ok).map((x) => view?.tools.find((tl) => tl.id === x.tool)?.label ?? x.tool);
        codexConnected = r.some((x) => x.ok && x.tool === "codex");
        toast(ok.length ? t("connectDone", { tools: ok.join(", ") }) : t("connectFailed"));
        render(true);
      });
      return;
    case "obRemove":
      return void act(() => api.removeMember(el.dataset.id!));
    case "obFinish":
      return void act(() => api.onboardFinish()).then(() => {
        mode = "home";
        render(true);
      });
  }
});
modal.addEventListener("change", (e) => {
  const el = e.target as HTMLElement;
  if (el instanceof HTMLInputElement && el.id === "obCompany") {
    if (view) view.settings = { ...view.settings, companyName: el.value };
    void act(() => api.setSettings({ companyName: el.value }));
    return;
  }
  if (el instanceof HTMLSelectElement && el.id === "obTool") {
    obTool = el.value;
    return renderModal(true);
  }
  if (el instanceof HTMLSelectElement && el.dataset.merge && el.value) void act(() => api.mergeMember(el.dataset.merge!, el.value));
  if (el instanceof HTMLInputElement && el.dataset.rename && el.value.trim()) void act(() => api.updateMember(el.dataset.rename!, { name: el.value }));
});

function paintPortraits(root: HTMLElement): void {
  root.querySelectorAll<HTMLImageElement>("img[data-portrait]").forEach((img) => {
    img.src = portrait(img.dataset.portrait!, { agent: img.dataset.agent === "1" });
  });
}

// ---------- side panel ----------

function chooserHtml(key: string, current?: string): string {
  if (chooser !== key) return "";
  const tool = key.split(":")[0];
  const opts = members()
    .filter((m) => m.id !== current && takes(m, tool))
    .map((m) => `<button class="pick" data-act="move" data-key="${esc(key)}" data-to="${esc(m.id)}">${esc(m.name)} <span class="muted">${esc(m.role)}</span></button>`)
    .join("");
  return `<div class="chooser">${opts}
    <button class="pick strong" data-act="move" data-key="${esc(key)}" data-to="new">${esc(t("newPerson"))}</button>
    <button class="pick" data-act="move" data-key="${esc(key)}" data-to="none">${esc(t("nobody"))}</button></div>`;
}

/** Days since anything moved, once it has been long enough to be worth saying. */
const IDLE_FROM_DAYS = 3;
/** Conversations the person card keeps; the whole list lives at the desk. */
const CARD_CHATS = 5;
const idleDays = (m: Mem): number | undefined => (m.idleDays !== undefined && m.idleDays >= IDLE_FROM_DAYS ? m.idleDays : undefined);

/** What someone is: the manager, an agent or a freelancer. */
const badgeHtml = (m: MemberView) =>
  isLead(m) || m.profile ? `<span class="agent">${esc(t(isLead(m) ? "leadTitle" : "agentBadge"))}</span>` : `<span class="free">${esc(t("freelanceBadge"))}</span>`;

function personRow(m: Mem, action = true): string {
  const a = m.activity;
  const idle = a.presence === "off" ? idleDays(m) : undefined;
  const sub = !action || a.presence === "off" ? (idle !== undefined ? `${m.role} · ${t("idleFor", { n: idle })}` : m.role) : `${a.label ? `${a.label} · ` : ""}${where(a.tool, a.origin)}`;
  return `<li data-person="${esc(m.id)}">
    <img alt="" data-portrait="${esc(m.id)}" data-agent="${m.profile ? 1 : 0}"/>
    <span class="grow"><b>${esc(m.name)}</b> ${badgeHtml(m)}<br/><span class="small muted">${esc(sub)}</span></span>
    ${action
      ? `<span class="col"><button class="btn small" data-act="open" data-id="${esc(m.id)}" title="${esc(t("continueHint"))}">${esc(a.presence === "done" ? t("look") : t("continue"))}</button>
         ${a.presence === "waiting" || a.presence === "done" ? `<button class="link" data-act="ack" data-id="${esc(m.id)}">${esc(t("ack"))}</button>` : ""}</span>`
      : `<span class="dot ${a.presence}"></span>`}
  </li>`;
}

/** The sections the person has opened or closed; kept while the panel is redrawn. */
const folds = new Map<string, boolean>();

/** A section that opens on a click: its name, a few words on its state, and what is inside. */
function fold(id: string, title: string, summary: string, body: string, byDefault = false): string {
  return `<details class="fold" data-fold="${id}" ${folds.get(id) ?? byDefault ? "open" : ""}><summary><b>${esc(title)}</b><span class="small muted">${esc(summary)}</span></summary><div class="fold-b">${body}</div></details>`;
}

/** The longer explanation, for whoever wants it. */
function more(id: string, text: string): string {
  return `<details class="more" data-fold="more-${id}" ${folds.get(`more-${id}`) ? "open" : ""}><summary>${esc(t("moreInfo"))}</summary><p class="small muted">${esc(text)}</p></details>`;
}

/** The last day's jobs, the newest first. */
function todayJobsHtml(): string {
  const since = Date.now() - 86_400_000;
  const list = (view?.jobs ?? []).filter((j) => Date.parse(j.at) > since).slice(-5).reverse();
  if (!list.length) return "";
  const rows = list.map((j) => {
    const live = j.key && !j.key.startsWith("new:") ? j.key : undefined;
    return `<li><span class="grow"><b>${esc(memberById(j.to)?.name ?? j.to)}</b><br/><span class="small muted">${esc(j.task.length > 90 ? j.task.slice(0, 90) + "…" : j.task)}</span>
      ${live ? `<br/><button class="link" data-act="openSession" data-key="${esc(live)}">${esc(t("jobOpen"))}</button>` : ""}</span><span class="tag job-${esc(j.state)}">${esc(t(`jobState_${j.state}` as Key))}</span></li>`;
  });
  return `<h3>${esc(t("homeJobs"))}</h3><ul class="items">${rows.join("")}</ul>`;
}

function homeHtml(): string {
  const v = view!;
  const o = v.office!;
  const limited = members().filter((m) => m.limit);
  const waiting = members().filter((m) => m.activity.presence === "waiting" && !m.limit);
  const working = members().filter((m) => m.activity.presence === "working");
  const done = members().filter((m) => m.activity.presence === "done" && !m.limit);
  const parts: string[] = [`<h2>${esc(t("homeTitle"))}</h2>`];
  const tile = (n: number, label: string, dot: string) => `<div class="stat ${n ? "" : "zero"}"><b>${n}</b><span class="small"><span class="dot ${dot}"></span>${esc(label)}</span></div>`;
  if (members().length) {
    parts.push(`<div class="stats">${tile(working.length, t("statWorking"), "working")}${tile(waiting.length, t("statWaiting"), "waiting")}${tile(done.length, t("statDone"), "done")}</div>`);
  }
  parts.push(updateHtml(), healthHtml(), leadCardHtml());
  if (v.settings.roomsNotice) {
    parts.push(`<div class="card intro"><b>${esc(t("roomsNoticeTitle"))}</b><p class="small">${esc(t("roomsNotice"))}</p>
      <button class="btn small" data-act="roomsOpen">${esc(t("roomsOpenAll"))}</button> <button class="btn small secondary" data-act="roomsKeep">${esc(t("roomsKeep"))}</button></div>`);
  }
  if (!introSeen()) {
    parts.push(`<div class="card intro"><b>${esc(t("introTitle"))}</b>
      <ul class="legend">
        <li><span class="dot working"></span>${esc(t("introWorking"))}</li>
        <li><span class="dot waiting"></span>${esc(t("introWaiting"))}</li>
        <li><span class="dot done"></span>${esc(t("introDone"))}</li>
        <li><span class="dot off"></span>${esc(t("introOff"))}</li>
      </ul>
      <p class="small">${esc(t("introClick"))}</p>
      <button class="btn small" data-act="introOk">${esc(t("introOk"))}</button></div>`);
  }

  for (const m of limited) {
    parts.push(`<div class="card alert"><b>${esc(t("limitTitle", { name: m.name, tool: toolName(m.limit!.tool) }))}</b>
      ${m.limit!.resetsAt ? `<div class="small">${esc(t("limitResets", { t: time(m.limit!.resetsAt) }))}</div>` : m.limit!.text ? `<div class="small muted">${esc(m.limit!.text)}</div>` : ""}
      ${boundHistory(m)
        ? `<div class="small muted">${esc(t("limitBound", { name: m.name, tool: toolLabel(m.profile!.tool!) }))}</div></div>`
        : `<div class="row"><button class="btn small" data-act="handoff" data-id="${esc(m.id)}">${esc(t("limitAction"))}</button></div></div>`}`);
  }
  if (waiting.length) parts.push(`<h3 class="hot">${esc(t("waitingTitle"))}</h3><ul class="people">${waiting.map((m) => personRow(m)).join("")}</ul>`);
  if (done.length) parts.push(`<h3>${esc(t("doneTitle"))}</h3><ul class="people">${done.map((m) => personRow(m)).join("")}</ul>`);
  parts.push(`<h3>${esc(t("workingTitle"))}</h3>`);
  parts.push(working.length ? `<ul class="people">${working.map((m) => personRow(m)).join("")}</ul>` : `<p class="small muted">${esc(t("nobodyBusy"))}</p>`);
  parts.push(todayJobsHtml());

  if (!v.settings.connected && v.aiFound.length) {
    parts.push(`<div class="card"><b>${esc(t("connectTitle"))}</b><p class="small">${esc(t("connectWhy"))}</p>
      <button class="btn small" data-act="connect" ${v.busy ? "disabled" : ""}>${esc(t("connectOn"))}</button></div>`);
  }

  if (o.visitors.length || o.pendingCount) {
    let body = `<p class="small muted">${esc(t("newWhy"))}</p>`;
    if (o.visitors.length) {
      body += `<ul class="items">`;
      for (const vis of o.visitors) {
        body += `<li><span class="grow"><button class="link strong" data-act="visitor" data-key="${esc(vis.key)}">${esc(vis.activity.label ?? "")}</button><br/><span class="small muted">${esc(where(vis.activity.tool, vis.activity.origin))}</span></span>
          <button class="btn small secondary" data-act="chooser" data-key="${esc(vis.key)}">${esc(t("whose"))}</button></li>${chooserHtml(vis.key)}`;
      }
      body += `</ul>`;
    }
    if (o.pendingCount) body += `<button class="btn small secondary" data-act="sort" ${v.busy ? "disabled" : ""}>${esc(t("placeNow"))} (${o.pendingCount})</button>`;
    parts.push(fold("new", t("newTitle"), String(o.visitors.length + o.pendingCount), body, true));
  }

  if (v.recent.length) {
    let body = `<p class="small muted">${esc(t("sortedWhy"))}</p><ul class="items">`;
    for (const r of v.recent) {
      body += `<li><span class="grow">${esc(r.label)}<br/><span class="small muted">${esc(toolName(r.tool))} ${esc(t("addedTo", { name: r.memberName }))}</span></span>
        <button class="btn small secondary" data-act="chooser" data-key="${esc(r.key)}">${esc(t("change"))}</button></li>${chooserHtml(r.key, r.memberId)}`;
    }
    parts.push(fold("sorted", t("sortedTitle"), String(v.recent.length), `${body}</ul>`));
  }

  parts.push(roomsHtml(), visitsHtml());
  parts.push(`<p class="small muted">${esc(t("floorHint"))}</p>`);
  if (v.floor) parts.push(`<p><button class="link" data-act="floorReset">${esc(t("floorReset"))}</button></p>`);
  const crew = [...members().filter((m) => m.profile), ...members().filter((m) => !m.profile)];
  if (crew.length) parts.push(fold("crew", t("homeCrew"), String(crew.length), `<p class="small muted">${esc(t("crewHint"))}</p><ul class="people">${crew.map((m) => personRow(m, false)).join("")}</ul>`));
  const field = (id: string, label: Key, max: number) => `<label class="field">${esc(t(label))}<input id="${id}" type="text" maxlength="${max}" spellcheck="false"/></label>`;
  parts.push(fold("hire", t("hireTitle"), "", `<p class="small muted">${esc(t("hireHint"))}</p>${field("hireName", "hireName", 40)}${field("hireRole", "hireRole", 60)}${field("hireFolder", "hireFolder", 260)}<button class="btn small secondary" data-act="hire">${esc(t("hireAdd"))}</button>${(view?.offices?.length ?? 0) > 1 ? `<p class="small muted">${esc(t("buildWhy"))}</p><button class="btn small secondary" data-act="build" ${view?.busy ? "disabled" : ""}>${esc(t("buildGo"))}</button>` : ""}`, !crew.length));
  return parts.join("");
}

/** The rooms, who sits in each, and the box that opens a new one. */
function roomsHtml(): string {
  if (!members().length) return "";
  const rows = roomsNow().map((r, i) => {
    const who = members().filter((m) => roomIdOf(m) === r.id).map((m) => m.name);
    if (roomEditing === r.id) {
      return `<li><span class="grow"><input id="roomRename" type="text" maxlength="40" value="${esc(r.name)}"/></span>
        <button class="btn small secondary" data-act="roomSave" data-room="${esc(r.id)}">${esc(t("save"))}</button><button class="link" data-act="roomCancel">${esc(t("roomCancel"))}</button></li>`;
    }
    return `<li><span class="room-chip" style="background:${roomTint(i)}"></span><span class="grow"><b>${esc(r.name)}</b>${r.locked ? ` <span class="tag" title="${esc(t("roomLockedHint"))}">${esc(t("roomLocked"))}</span>` : ""}<br/><span class="small muted">${esc(who.length ? who.join(", ") : t("roomEmpty"))}</span></span>
      <span class="col"><button class="link" data-act="roomNotes" data-room="${esc(r.id)}" title="${esc(t("roomNotesHint"))}">${esc(t("roomNotes"))}</button>
      <button class="link" data-act="roomLock" data-room="${esc(r.id)}" title="${esc(t(r.locked ? "roomUnlockHint" : "roomLockHint"))}">${esc(t(r.locked ? "roomUnlock" : "roomLock"))}</button>
      <button class="link" data-act="roomEdit" data-room="${esc(r.id)}">${esc(t("roomRename"))}</button>
      <button class="link danger" data-act="roomRemove" data-room="${esc(r.id)}">${esc(t("roomClose"))}</button></span></li>`;
  });
  return fold("rooms", t("roomsTitle"), String(rows.length), `<p class="small muted">${esc(t("roomsWhy"))}</p>
    ${rows.length ? `<ul class="items">${rows.join("")}</ul>` : ""}
    <div class="row"><input id="roomName" type="text" maxlength="40" placeholder="${esc(t("roomNamePh"))}"/><button class="btn small secondary" data-act="roomAdd">${esc(t("roomAdd"))}</button></div>`);
}

/** What one visit handed over, in a few words. */
function visitWhat(x: Visit): string {
  if (x.read) return t("visitRead", { title: chatTitle(x.read) ?? x.read });
  const got = [x.found?.length ? t("visitFound", { n: x.found.length }) : "", x.notes ? t("visitNotes") : ""].filter(Boolean).join(", ");
  return `${t("visitSearched", { q: x.query ?? "" })} · ${got || t("visitNothing")}`;
}

/** A question is closed by its second line; one left open this long got no answer at all. */
const ASK_OPEN_MS = 5 * 60_000;

/** The latest trips, newest first: looks into other rooms, and questions put to a colleague (one row each). */
function visitsHtml(): string {
  const all = view?.visits ?? [];
  // A question's two lines make one row: the arrival carries the time, the second line how it ended.
  const closing = new Map(all.filter((x) => x.to && x.id && (x.answer || x.failed)).map((x) => [x.id!, x]));
  const starts = new Set(all.filter((x) => x.to && x.id && !x.answer && !x.failed).map((x) => x.id!));
  const list = all.filter((x) => !(x.to && x.id && (x.answer || x.failed) && starts.has(x.id))).reverse().slice(0, 8);
  if (!list.length) return "";
  const room = (id?: string) => roomsNow().find((r) => r.id === id)?.name ?? id ?? "";
  // A visitor from another office is nobody here, so the log carries their name.
  const visitor = (x: Visit) => (x.fromOffice ? `<b>${esc(x.fromName ?? t("visitStranger"))} (${esc(x.fromOffice)})</b>` : person(x.from));
  const person = (id?: string) => {
    const who = memberById(id);
    return who ? `<button class="link strong" data-person="${esc(who.id)}">${esc(who.name)}</button>` : `<b>${esc(t("visitStranger"))}</b>`;
  };
  // Open by itself while a colleague is being asked something.
  const asking = list.some((x) => x.to && !x.answer && !x.failed && !closing.has(x.id ?? "") && Date.now() - Date.parse(x.at) < ASK_OPEN_MS);
  return fold("visits", t("visitsTitle"), String(list.length), `<p class="small muted">${esc(t("visitsWhy"))}</p><ul class="items">${list.map((x) => {
    const why = x.why ? `<br/><span class="small">${esc(x.why)}</span>` : "";
    if (x.to) {
      const end = x.answer || x.failed ? x : closing.get(x.id ?? "");
      const waiting = !end && Date.now() - Date.parse(x.at) < ASK_OPEN_MS;
      const how = end?.answer ? t("askAnswered", { a: end.answer }) : end?.failed ? t("askFailed", { why: end.failed }) : waiting ? t("askWaiting") : t("askNoAnswer");
      return `<li class="asked" data-ask="${esc(x.id ?? "")}"><span class="grow">${visitor(x)} → ${person(x.to)} <span class="tag">${esc(t("askTag"))}</span><br/>
        <span class="small muted">${esc(time(x.at))} · ${esc(t("askAsked", { q: x.ask ?? "" }))}</span><br/><span class="small ${end?.answer ? "" : "muted"}">${esc(how)}</span>${why}</span></li>`;
    }
    return `<li><span class="grow">${visitor(x)} → ${esc(room(x.room) || t("seatCommon"))}<br/>
      <span class="small muted">${esc(time(x.at))} · ${esc(visitWhat(x))}</span>${why}</span></li>`;
  }).join("")}</ul>`, asking);
}

function statusLine(m: MemberView): string {
  const a = m.activity;
  const w = where(a.tool, a.origin);
  if (a.presence === "working") return t("statusWorking", { where: w });
  if (a.presence === "waiting") return t("statusWaiting", { where: w });
  if (a.presence === "done") return t("statusDone", { where: w });
  const lastAt = [...m.sessions].map((s) => s.startedAt ?? "").sort().at(-1);
  return t("statusResting", { when: ago(lastAt) });
}

const L = (x: { tr: string; en: string }) => x[view?.lang ?? "en"];
const toolLabel = (id: string) => view?.toolNames[id] ?? id;

/** The tool picker: installed tools, plus the agent's current one if it is gone from this computer. */
/** Where each agent-holding tool's conversations come from. */
const AGENT_HISTORY: Record<string, string> = { claude: "claude-code", codex: "codex", kimi: "kimi", agy: "antigravity" };

/** The AI an agent is bound to, as a history tool; undefined for freelancers. */
function boundHistory(m: { profile?: { tool?: string } }): string | undefined {
  return m.profile?.tool ? AGENT_HISTORY[m.profile.tool] : undefined;
}

/** Whether a conversation in `tool` may join this member: agents only take their own AI's. */
function takes(m: { profile?: { tool?: string } }, tool: string | undefined): boolean {
  const own = boundHistory(m);
  return !own || !tool || own === tool;
}

/** The AIs an agent can be hired into: installed tools that have agents of their own. */
/** Where the agent is installed in its own AI, and that the other AIs don't see it. */
function installedNote(m: MemberView): string {
  const g = view!.installed[m.id];
  const tool = toolLabel(m.profile!.tool!);
  if (!g) return "";
  if (g.state !== "installed") {
    return `<p class="small warn">${esc(t(g.state === "taken" ? "installTaken" : "installFailed", { name: m.name, tool, id: m.id, file: g.file }))}</p>`;
  }
  const codex = m.profile!.tool === "codex";
  const cmd = codex ? "" : `${m.profile!.tool} --agent ${m.id}`;
  return `<div class="card installed"><p class="small">${esc(t(codex ? "installedCodex" : "installedIn", { name: m.name, tool }))}</p>
    ${cmd ? `<p class="small">${esc(t("installedStart", { name: m.name }))} <code>${esc(cmd)}</code></p>` : ""}
    <p class="small muted">${esc(t("installedFile", { file: g.file }))}</p></div>`;
}

function toolSelect(attr: string, current: string | undefined): string {
  const v = view!;
  const opts = v.tools.filter((tl) => v.agentTools.includes(tl.id)).map((tl) => ({ id: tl.id, label: tl.label }));
  if (!opts.length) return `<p class="small warn">${esc(t("toolNoneAgents"))}</p>`;
  if (current && !v.agentCapable.includes(current)) current = undefined;
  if (current && !opts.some((o) => o.id === current)) opts.unshift({ id: current, label: `${toolLabel(current)} ${t("toolMissing")}` });
  const none = current ? "" : `<option value="" selected disabled>${esc(t("toolChoose"))}</option>`;
  return `<select ${attr}>${none}${opts.map((o) => `<option value="${esc(o.id)}" ${o.id === current ? "selected" : ""}>${esc(o.label)}</option>`).join("")}</select>`;
}

/** Character chips; the chosen ones are pressed, the ones that cannot be added are dimmed. */
function traitChips(chosen: string[], act: string): string {
  const v = view!;
  return `<div class="traits">${v.traits
    .map((tr) => {
      const on = chosen.includes(tr.id);
      const clash = chosen.map((c) => v.traits.find((x) => x.id === c)).find((c) => c && (c.clashes.includes(tr.id) || tr.clashes.includes(c.id)));
      const full = !on && chosen.length >= v.maxTraits;
      const why = clash ? t("charClash", { a: L(clash.name) }) : full ? t("charFull", { n: v.maxTraits }) : L(tr.blurb);
      return `<button class="trait ${on ? "on" : ""}" data-act="${act}" data-trait="${esc(tr.id)}" aria-pressed="${on}" title="${esc(why)}" ${!on && (clash || full) ? "disabled" : ""}>
        <img alt="" src="${signIcon(tr.sign)}"/><span><b>${esc(L(tr.name))}</b><span class="small muted">${esc(L(tr.blurb))}</span></span></button>`;
    })
    .join("")}</div>`;
}

function toggle(list: string[], id: string): string[] {
  return list.includes(id) ? list.filter((x) => x !== id) : [...list, id].slice(0, view?.maxTraits ?? 2);
}

/** Keeps what was typed in the draft before the page is drawn again. */
function keepDraftText(): void {
  if (!rulesDraft) return;
  const r = document.getElementById("rRules") as HTMLTextAreaElement | null;
  const n = document.getElementById("rNotes") as HTMLTextAreaElement | null;
  const c = document.getElementById("rCustom") as HTMLTextAreaElement | null;
  const tl = document.getElementById("rTool") as HTMLSelectElement | null;
  if (r) rulesDraft.rules = r.value;
  if (n) rulesDraft.notes = n.value;
  if (c) rulesDraft.custom = c.value;
  if (tl) rulesDraft.tool = tl.value;
}

function personHtml(m: MemberView): string {
  const v = view!;
  const a = m.activity;
  const tools = new Map<string, number>();
  for (const s of m.sessions) tools.set(toolName(s.tool), (tools.get(toolName(s.tool)) ?? 0) + 1);
  const head = editing
    ? `<div class="edit"><label>${esc(t("name"))}<input id="eName" value="${esc(m.name)}" maxlength="30"/></label>
       <label>${esc(t("role"))}<input id="eRole" value="${esc(m.role)}" maxlength="80"/></label>
       <label>${esc(t("about"))}<textarea id="eSummary" rows="3" maxlength="200">${esc(m.summary)}</textarea></label>
       <div class="row"><button class="btn small" data-act="saveEdit">${esc(t("save"))}</button><button class="btn small secondary" data-act="cancelEdit">${esc(t("rulesCancel"))}</button></div></div>`
    : `<div class="personhead"><img alt="" data-portrait="${esc(m.id)}" data-agent="${m.profile ? 1 : 0}"/>
       <div><h2>${esc(m.name)} ${badgeHtml(m)}</h2><div class="role">${esc(m.role)}</div></div>
       <button class="link editpen" data-act="edit" title="${esc(t("rename"))}" aria-label="${esc(t("rename"))}">✎</button></div>
       <p>${esc(m.summary)}</p>`;

  const parts = [`<button class="back" data-act="home">${esc(t("back"))}</button>`, head];
  // An agent is bound to the AI it was hired into; only an agent from an older version without one gets to pick.
  const bound = !!m.profile?.tool && v.agentCapable.includes(m.profile.tool);
  if (m.profile && !editing) {
    const tool = m.profile.tool;
    parts.push(
      bound
        ? `<div class="worksin" style="--tool:${toolColor(tool!)}"><span class="small">${esc(t("toolBound", { tool: toolLabel(tool!) }))}${v.agentTools.includes(tool!) ? "" : ` ${esc(t("toolMissing"))}`}</span></div>`
        : `<div class="worksin" style="--tool:var(--muted)"><label class="small">${esc(t("toolWorksIn"))} ${toolSelect('data-tool-of="1"', undefined)}</label></div>`,
    );
    if (bound) parts.push(installedNote(m));
  }
  parts.push(`<div class="status ${a.presence}"><span class="dot ${a.presence}"></span>${esc(statusLine(m))}</div>`);
  if (a.presence !== "off" && a.label) parts.push(`<p class="small muted">${esc(t("lastChat", { title: a.label }))}</p>`);
  const idle = a.presence === "off" ? idleDays(m as Mem) : undefined;
  if (idle !== undefined) parts.push(`<p class="small idle">${esc(t("idleNote", { n: idle }))}</p>`);
  parts.push(usageHtml(m as Mem));

  if (m.limit) {
    parts.push(`<div class="card alert"><b>${esc(t("limitTitle", { name: m.name, tool: toolName(m.limit.tool) }))}</b>
      ${m.limit.resetsAt ? `<div class="small">${esc(t("limitResets", { t: time(m.limit.resetsAt) }))}</div>` : ""}</div>`);
  }

  // An agent with no conversation in its own AI yet has nothing to continue: starting is the way in.
  const ownChat = !bound || m.sessions.some((r) => takes(m, r.tool));
  const home = m.profile?.tool && v.tools.find((tl) => tl.id === m.profile!.tool);
  const primary = m.limit && !bound
    ? `<button class="btn big" data-act="handoff" data-id="${esc(m.id)}" ${v.busy ? "disabled" : ""}>${esc(t("limitAction"))}</button>`
    : !ownChat
    ? home
      ? `<button class="btn big" data-act="start" data-tool="${esc(home.id)}" title="${esc(t("startNewHint"))}">${esc(t("startHome", { tool: home.label }))}</button>`
      : ""
    : `<button class="btn big" data-act="open" data-id="${esc(m.id)}" title="${esc(t("continueHint"))}">${esc(a.presence === "done" ? t("look") : t("continue"))}</button>`;
  const ackBtn = a.presence === "waiting" || a.presence === "done" ? `<button class="btn secondary" data-act="ack" data-id="${esc(m.id)}">${esc(t("ack"))}</button>` : "";
  parts.push(`<div class="row actions">${primary}${ackBtn}
    ${home && ownChat ? `<button class="btn secondary" data-act="start" data-tool="${esc(home.id)}" title="${esc(t("startNewHint"))}">${esc(t("startHome", { tool: home.label }))}</button>` : ""}
    ${bound ? "" : `<button class="btn secondary" data-act="toggleStart" title="${esc(t("startNewHint"))}">${esc(t("startNew"))} ▾</button>`}</div>`);
  if (m.limit && bound) parts.push(`<p class="small muted">${esc(t("limitBound", { name: m.name, tool: toolLabel(m.profile!.tool!) }))}</p>`);
  if (bound && !ownChat) parts.push(`<p class="small muted">${esc(t("noOwnChatYet", { name: m.name, tool: toolLabel(m.profile!.tool!) }))}</p>`);
  if (bound && !home) {
    const get = v.missing.find((x) => x.label === toolLabel(m.profile!.tool!));
    parts.push(`<p class="small warn">${esc(t("boundMissing", { name: m.name, tool: toolLabel(m.profile!.tool!) }))}
      ${get ? `<button class="link" data-act="site" data-url="${esc(get.site)}">${esc(t("getTool", { tool: get.label }))}</button>` : ""}</p>`);
  }
  if (startOpen && !bound) {
    const pick = (tl: View["tools"][number]) => `<button class="pick" data-act="start" data-tool="${esc(tl.id)}">${esc(t("startNewIn", { tool: tl.label }))}</button>`;
    const cli = v.tools.filter((tl) => tl.kind === "cli");
    const apps = v.tools.filter((tl) => tl.kind === "app");
    parts.push(`<div class="chooser">
      ${cli.length ? `<div class="pick-h">${esc(t("startCli"))}</div>${cli.map(pick).join("")}` : ""}
      ${apps.length ? `<div class="pick-h">${esc(t("startApps"))}</div><p class="small muted">${esc(m.profile ? t("startAppsWhyRules") : t("startAppsWhy"))}</p>${apps.map(pick).join("")}` : ""}
      ${v.missing.length ? `<details class="missing"><summary class="small">${esc(t("startMissing", { n: v.missing.length }))}</summary>
        <div class="row">${v.missing.map((x) => `<button class="link" data-act="site" data-url="${esc(x.site)}">${esc(x.label)}</button>`).join("")}</div></details>` : ""}
    </div>`);
  }

  if (handoff && handoff.memberId === m.id) {
    parts.push(`<div class="card"><b>${esc(t("handoffTitle"))}: ${esc(handoff.title)}</b><p class="small muted">${esc(t("handoffWhy"))}</p>
      <div class="note">${esc(handoff.note)}</div>
      <div class="row">${v.tools.filter((tl) => tl.canStart).map((tl) => `<button class="btn small" data-act="handoffStart" data-tool="${esc(tl.id)}">${esc(t("startNewIn", { tool: tl.label }))}</button>`).join("")}
      <button class="btn small secondary" data-act="copy">${esc(t("copy"))}</button></div></div>`);
  }

  // Rules: what turns a crew member into an agent.
  if (!isLead(m)) parts.push(`<h3>${esc(m.profile ? t("rulesTitleStaff") : t("rulesTitleFree"))}</h3>`);
  if (isLead(m)) {
    // Nothing to make: the manager is not an agent of one job.
  } else if (rulesDraft && rulesDraft.memberId === m.id) {
    parts.push(`<div class="card"><p class="small">${esc(t(m.profile || m.sessions.length ? "rulesDraftTitle" : "rulesWriteTitle"))}</p>
      <textarea id="rRules" rows="8">${esc(rulesDraft.rules)}</textarea>
      <label class="small muted">${esc(t("rulesNotes"))}<textarea id="rNotes" rows="4">${esc(rulesDraft.notes)}</textarea></label>
      ${m.profile ? "" : `<h4>${esc(t("toolPickTitle"))}</h4><p class="small muted">${esc(t("toolPickWhy", { name: m.name }))}</p>${toolSelect('id="rTool"', rulesDraft.tool)}
      <h4>${esc(t("charTitle"))} <span class="small muted">${esc(t("charOptional"))}</span></h4><p class="small muted">${esc(t("charWhy", { n: v.maxTraits }))}</p>
      ${traitChips(rulesDraft.traits, "draftTrait")}
      <label class="small muted">${esc(t("charCustom"))}<textarea id="rCustom" rows="3" placeholder="${esc(t("charCustomPh"))}">${esc(rulesDraft.custom)}</textarea></label>`}
      <div class="row"><button class="btn small" data-act="rulesSave">${esc(m.profile ? t("rulesSaveExisting") : t("rulesApprove", { name: m.name }))}</button>
      <button class="btn small secondary" data-act="rulesCancel">${esc(t("rulesCancel"))}</button></div></div>`);
  } else if (m.profile) {
    parts.push(`<ul class="rules">${m.profile.rules.map((r) => `<li>${esc(r)}</li>`).join("")}</ul>
      ${m.profile.notes ? `<p class="small muted">${esc(m.profile.notes)}</p>` : ""}
      <div class="row"><button class="btn small secondary" data-act="rulesEdit">${esc(t("rulesEdit"))}</button>
      <button class="btn small secondary" data-act="rulesRemove">${esc(t("rulesRemove"))}</button></div>`);
    const p = m.profile.persona;
    parts.push(`<h3>${esc(t("charTitle"))}</h3><p class="small muted">${esc(t("charWhy", { n: v.maxTraits }))}</p>
      ${traitChips(p?.traits ?? [], "trait")}
      <label class="small muted">${esc(t("charCustom"))}<textarea id="pCustom" rows="3" placeholder="${esc(t("charCustomPh"))}">${esc(p?.custom ?? "")}</textarea></label>
      <div class="row"><button class="btn small secondary" data-act="charSave">${esc(t("charSave"))}</button></div>`);
    const fl = folderInfo.get(m.id);
    parts.push(`<h3>${esc(t("folderTitle"))}</h3><p class="small muted">${esc(t("folderWhy", { name: m.name }))}</p>
      ${fl === undefined
        ? `<button class="btn small secondary" data-act="folders">${esc(t("folderLoad"))}</button>`
        : fl === null
          ? `<p class="small muted">${esc(t("loading"))}</p>`
          : fl.length
            ? `<div class="folders">${fl.map((f) => `<label class="check"><input type="checkbox" data-folder="${esc(f.path)}" ${f.on ? "checked" : ""}/> <b>${esc(f.label)}</b> <span class="small muted">${esc(t("folderConv", { n: f.conversations }))}</span>
                ${f.others.length ? `<span class="small warn">${esc(t("folderShared", { names: f.others.join(", ") }))}</span>` : ""}</label>`).join("")}</div>`
            : `<p class="small muted">${esc(t("folderNone"))}</p>`}`);
  } else if (!m.sessions.length) {
    // Nothing to read rules from yet: the person writes them.
    parts.push(`<p class="small">${esc(t("rulesNoneNew", { name: m.name }))}</p>
      <button class="btn small" data-act="rulesWrite" ${v.agentTools.length ? "" : "disabled"}>${esc(t("rulesWrite"))}</button>
      ${v.agentTools.length ? "" : `<p class="small muted">${esc(t("toolNoneAgents"))}</p>`}`);
  } else {
    parts.push(`<p class="small">${esc(t("rulesNone", { name: m.name }))}</p>
      <button class="btn small" data-act="rulesDraft" ${v.busy || !v.ai.length || !v.agentTools.length ? "disabled" : ""}>${esc(t("rulesMake"))}</button>
      ${!v.agentTools.length ? `<p class="small muted">${esc(t("toolNoneAgents"))}</p>` : v.ai.length ? "" : `<p class="small muted">${esc(v.aiFound.length ? t("needAiSetting") : t("errNoAi"))}</p>`}`);
  }

  const wf = workInfo.get(m.id);
  if (wf === undefined) {
    workInfo.set(m.id, null);
    void act(() => api.workFolders(m.id)).then((r) => {
      workInfo.set(m.id, r ?? []);
      render(true);
    });
  }
  parts.push(leadHtml(m));
  const seat = roomIdOf(m);
  parts.push(isLead(m) ? `<h3>${esc(t("seatTitle"))}</h3><p class="small muted">${esc(t("seatLead", { name: m.name }))}</p>` : `<h3>${esc(t("seatTitle"))}</h3><p class="small muted">${esc(t("seatWhy", { name: m.name }))}</p>
    ${roomsNow().length
      ? `<select data-seat-of="${esc(m.id)}"><option value="">${esc(t("seatCommon"))}</option>${roomsNow().map((r) => `<option value="${esc(r.id)}" ${r.id === seat ? "selected" : ""}>${esc(r.name)}</option>`).join("")}</select>`
      : `<p class="small muted">${esc(t("seatNone"))}</p>`}`);
  const elsewhere = (view?.offices ?? []).filter((o) => !o.current);
  if (elsewhere.length) parts.push(`<h3>${esc(t("moveTitle"))}</h3><p class="small muted">${esc(t("moveWhy", { name: m.name }))}</p>
    <select data-move-of="${esc(m.id)}"><option value="">${esc(t("movePick"))}</option>${elsewhere.map((o) => `<option value="${esc(o.id)}">${esc(o.name || view?.settings.companyName || t("officeMain"))}</option>`).join("")}</select>`);
  // The manager keeps to its own folder.
  if (!isLead(m)) parts.push(`<h3>${esc(t("workTitle"))}</h3><p class="small muted">${esc(t("workWhy", { name: m.name }))}</p>
    ${wf ? (wf.length ? `<ul class="items">${wf.map((f, i) => `<li><span class="grow">${esc(f)}</span><button class="link danger" data-act="workRemove" data-i="${i}">${esc(t("workRemove"))}</button></li>`).join("")}</ul>` : `<p class="small muted">${esc(t("workNone"))}</p>`) : `<p class="small muted">${esc(t("loading"))}</p>`}
    <div class="row"><input id="workPath" type="text" placeholder="${esc(t("workPh"))}"/><button class="btn small secondary" data-act="workAdd">${esc(t("workAdd"))}</button></div>`);

  parts.push(`<h3>${esc(t("toolsTitle"))}</h3><div class="row">${[...tools].map(([k, n]) => `<span class="tag">${esc(k)} × ${n}</span>`).join("")}</div>`);

  // The card is about the person: their latest few conversations open at the desk, where the whole
  // list lives and where they are moved or removed.
  const sorted = [...m.sessions].sort((x, y) => (y.startedAt ?? "").localeCompare(x.startedAt ?? "")).slice(0, CARD_CHATS);
  parts.push(`<h3>${esc(t("historyTitle"))}</h3><ul class="items">${sorted.map((s: SessionRef) => {
    const key = `${s.tool}:${s.id}`;
    return `<li><span class="tag">${esc(day(s.startedAt))}</span><span class="grow"><button class="link title" data-act="openSession" data-key="${esc(key)}" title="${esc(t("openChatHint"))}">${esc(s.label ?? s.title ?? "")}</button><br/><span class="small muted">${esc(toolName(s.tool))}${takes(m, s.tool) ? "" : ` · ${esc(t("beforeHiring"))}`}</span></span></li>`;
  }).join("")}</ul>
    ${m.sessions.length ? `<button class="link" data-act="allChats" data-id="${esc(m.id)}">${esc(t("deskSeeAll"))}</button>` : ""}`);

  parts.push(`<button class="link more" data-act="toggleMore">${esc(t("more"))} ${moreOpen ? "▴" : "▾"}</button>`);
  if (moreOpen) {
    // The manager is neither merged away nor merged into.
    const others = isLead(m) ? [] : members().filter((x) => x.id !== m.id && !isLead(x));
    parts.push(`<div class="morebox">
      <button class="link" data-act="edit">${esc(t("rename"))}</button>
      ${others.length ? `<div class="row"><select id="mergeTarget">${others.map((x) => `<option value="${esc(x.id)}">${esc(x.name)}</option>`).join("")}</select><button class="btn small secondary" data-act="merge">${esc(t("merge"))}</button></div>` : ""}
      <button class="link danger" data-act="remove">${esc(t("removePerson"))}</button></div>`);
  }
  return parts.join("");
}

const isLead = (m?: MemberView) => !!(m as unknown as { lead?: boolean } | undefined)?.lead;

const leadNow = () => members().find((m) => isLead(m));
/** The AI tools a manager conversation can be started in; the first installed one is used. */
const LEAD_TOOLS = ["claude", "codex", "agy", "gemini", "qwen", "cursor-agent", "devin"];
const leadTool = () => LEAD_TOOLS.find((id) => view?.tools.some((tl) => tl.id === id));

/** Starts a new conversation with the manager on the desk. */
function talkToLead(): void {
  const m = leadNow();
  const tool = leadTool();
  if (!m) return;
  if (!tool) return toast(t("leadNoTool"));
  if (overPerson) closeOver();
  desk.startNew(m.id, tool);
}

/** The manager on the home page: add one, or talk to it. */
function leadCardHtml(): string {
  const m = leadNow();
  if (!m) {
    return `<div class="card lead"><b>${esc(t("leadTitle"))}</b><p class="small">${esc(t("leadShort"))}</p>${more("lead", t("leadWhy"))}
      <button class="btn small" data-act="leadAdd">${esc(t("leadAdd"))}</button></div>`;
  }
  const waiting = (view?.jobs ?? []).filter((j) => j.state === "asked").length;
  return `<div class="card lead"><div class="lead-row"><img alt="" data-portrait="${esc(m.id)}" data-agent="0"/><span class="grow"><b>${esc(m.name)}</b><br/><span class="small muted">${esc(waiting ? t("leadWaiting", { n: waiting }) : m.role)}</span></span>
    <button class="btn small" data-act="leadTalk">${esc(t("leadTalk", { name: m.name }))}</button></div>
    ${view?.settings.connected ? "" : `<p class="small warn">${esc(t("leadNeedsConnect"))}</p>`}</div>`;
}

/** The manager part of its own card: what it does, and the jobs it handed out. */
function leadHtml(m: MemberView): string {
  if (!isLead(m)) return "";
  const parts = [`<h3>${esc(t("leadTitle"))}</h3><p class="small">${esc(t("leadShort"))}</p>${more("leadOwn", t("leadWhy"))}
    <div class="row"><button class="btn small" data-act="leadTalk">${esc(t("leadTalk", { name: m.name }))}</button></div>`];
  if (!view?.settings.connected) parts.push(`<p class="small warn">${esc(t("leadNeedsConnect"))}</p>`);
  const mine = (view?.jobs ?? []).filter((j) => j.from === m.id).reverse().slice(0, 8);
  parts.push(`<h4>${esc(t("leadJobs", { name: m.name }))}</h4>`);
  if (!mine.length) return parts.join("") + `<p class="small muted">${esc(t("leadNoJobs", { name: m.name }))}</p>`;
  parts.push(`<ul class="items jobs-list">${mine.map((j) => {
    const live = j.key && !j.key.startsWith("new:") ? j.key : undefined;
    const acts = [
      live ? `<button class="link" data-act="openSession" data-key="${esc(live)}">${esc(t("jobOpen"))}</button>` : "",
      j.state === "running" || j.state === "stuck" ? `<button class="link danger" data-act="jobStop" data-id="${esc(j.id)}">${esc(t("jobStop"))}</button>` : "",
    ].join("");
    return `<li><span class="tag job-${esc(j.state)}">${esc(t(`jobState_${j.state}` as Key))}</span><span class="grow"><b>${esc(memberById(j.to)?.name ?? j.to)}</b> · ${esc(j.task.length > 140 ? j.task.slice(0, 140) + "…" : j.task)}
      ${j.state === "failed" && j.note ? `<br/><span class="small warn">${esc(j.note === "no-tool" ? t("jobNoTool") : explain(j.note))}</span>` : ""}<br/><span class="small muted">${esc(ago(j.at))}</span> ${acts}</span></li>`;
  }).join("")}</ul>`);
  return parts.join("");
}

// ---------- the manager's jobs, waiting for the person ----------

const jobsEl = document.createElement("div");
jobsEl.className = "jobs";
jobsEl.hidden = true;
document.body.append(jobsEl);
/** Jobs whose whole task is shown. */
const jobOpen = new Set<string>();
/** Jobs being started, so a second click does not start them twice. */
const jobStarting = new Set<string>();
let lastJobs = "";

/** One card per job the manager asked for, until the person starts it or declines it. */
function renderJobs(): void {
  // With jobs starting by themselves, a card is only for one that has been left waiting.
  const waiting = (view?.jobs ?? []).filter((j) => j.state === "asked" && view?.onboarded && (!view.settings.autoStart || Date.now() - Date.parse(j.at) > 60_000));
  const html = waiting.map((j) => {
    const from = memberById(j.from)?.name ?? j.from;
    const to = memberById(j.to)?.name ?? j.to;
    const long = j.task.length > 320;
    const text = long && !jobOpen.has(j.id) ? j.task.slice(0, 320) + "…" : j.task;
    const busy = jobStarting.has(j.id) ? "disabled" : "";
    return `<div class="job card" role="alert"><div class="job-h"><b>${esc(t("jobTitle", { from, to }))}</b><span class="small muted">${esc(ago(j.at))}</span></div>
      ${j.why ? `<div class="small muted">${esc(j.why)}</div>` : ""}
      <div class="job-task">${esc(text)}</div>
      ${long ? `<button class="link small" data-act="jobMore" data-id="${esc(j.id)}">${esc(t(jobOpen.has(j.id) ? "jobLess" : "jobMore"))}</button>` : ""}
      ${j.folder ? `<div class="small muted">${esc(t("jobFolder", { f: j.folder }))}</div>` : ""}
      <p class="small muted">${esc(t("jobWhy", { to }))}</p>
      <div class="row"><button class="btn small" data-act="jobStart" data-id="${esc(j.id)}" ${busy}>${esc(t("jobStart"))}</button><button class="btn small secondary" data-act="jobRefuse" data-id="${esc(j.id)}" ${busy}>${esc(t("jobRefuse"))}</button></div></div>`;
  }).join("");
  if (html === lastJobs) return;
  lastJobs = html;
  jobsEl.innerHTML = html;
  jobsEl.hidden = !waiting.length;
}

jobsEl.addEventListener("click", (e) => {
  const el = (e.target as HTMLElement).closest<HTMLElement>("[data-act]");
  const id = el?.dataset.id;
  if (!el || !id) return;
  const j = view?.jobs?.find((x) => x.id === id);
  switch (el.dataset.act) {
    case "jobMore":
      if (jobOpen.has(id)) jobOpen.delete(id);
      else jobOpen.add(id);
      return renderJobs();
    case "jobRefuse":
      void act(() => api.jobRefuse(id)).then((r) => r !== undefined && toast(t("jobRefused", { from: memberById(j?.from)?.name ?? "" })));
      return;
    case "jobStart":
      if (!j || jobStarting.has(id)) return;
      jobStarting.add(id);
      renderJobs();
      void desk.startJob(id, j.to).finally(() => {
        jobStarting.delete(id);
        renderJobs();
      });
      return;
  }
});

function visitorHtml(key: string): string {
  const vis = view?.office?.visitors.find((x) => x.key === key);
  if (!vis) {
    mode = "home";
    return homeHtml();
  }
  if (!peeks.has(key)) {
    peeks.set(key, null);
    void api.peek(key).then((p) => {
      peeks.set(key, p ?? null);
      if (mode === "visitor" && visitorKey === key) render(true);
    }).catch(() => undefined);
  }
  const p = peeks.get(key);
  const suggest = new Set(p?.suggest ?? []);
  const fits = members().filter((m) => takes(m, vis.activity.tool));
  const ordered = [...fits.filter((m) => suggest.has(m.id)), ...fits.filter((m) => !suggest.has(m.id))];
  const opts = ordered
    .map((m) => `<button class="pick ${suggest.has(m.id) ? "strong" : ""}" data-act="move" data-key="${esc(key)}" data-to="${esc(m.id)}">${esc(m.name)} <span class="muted">${esc(m.role)}</span>${suggest.has(m.id) ? ` <span class="small">· ${esc(t("peekSuggest"))}</span>` : ""}</button>`)
    .join("");
  const when = (iso?: string) => (iso ? new Date(iso).toLocaleString(view!.lang, { dateStyle: "medium", timeStyle: "short" }) : "");
  const details = !p
    ? `<p class="small muted">${esc(t("peekLoading"))}</p>`
    : `<div class="small muted">${esc(t("peekMeta", { folder: p.folder === "-" ? "—" : p.folder, n: p.userMessages, start: when(p.startedAt), last: when(p.lastAt) }))}</div>
      ${p.first ? `<div class="peek-h">${esc(t("peekFirst"))}</div><div class="quote">${esc(p.first)}</div>` : ""}
      ${p.recent.length ? `<div class="peek-h">${esc(t("peekRecent"))}</div>${p.recent.map((r) => `<div class="quote">${esc(r)}</div>`).join("")}` : ""}
      ${p.reply ? `<div class="peek-h">${esc(t("peekReply"))}</div><div class="quote reply">${esc(p.reply)}</div>` : ""}`;
  return `<button class="back" data-act="home">${esc(t("back"))}</button>
    <h2>${esc(t("visitorTitle"))}</h2>
    <div class="card"><b>${esc(p?.title ?? vis.activity.label ?? "")}</b><div class="small muted">${esc(where(vis.activity.tool, vis.activity.origin))}</div>
      ${details}
      <div class="row"><button class="btn small secondary" data-act="openSession" data-key="${esc(key)}">${esc(t("peekGo"))}</button></div></div>
    <p>${esc(t("visitorWhy"))}</p>
    <div class="chooser open">${opts}
      <button class="pick strong" data-act="move" data-key="${esc(key)}" data-to="new">${esc(t("newPerson"))}</button>
      <button class="pick" data-act="move" data-key="${esc(key)}" data-to="none">${esc(t("nobody"))}</button></div>`;
}

// ---------- phone access ----------

interface RemoteInfo {
  config: { enabled: boolean; keepAwake: boolean; onlyOnPower: boolean };
  needsLogin: boolean;
  needsHttps: boolean;
  url: string | null;
  error: string | null;
  awake: boolean;
  devices: { id: string; name: string; added: number; seen: number }[];
  hasPin: boolean;
}
interface RemotePairing {
  code: string;
  url: string;
  svg: string;
  until: number;
}
let remoteInfo: RemoteInfo | undefined;
let remotePairing: (RemotePairing & { devices: number }) | undefined;
let remoteTimer: ReturnType<typeof setTimeout> | undefined;

function remoteHtml(): string {
  const r = remoteInfo;
  if (!r) return "";
  const box = (k: keyof RemoteInfo["config"], label: string) =>
    `<label class="check"><input type="checkbox" data-remote="${k}" ${r.config[k] ? "checked" : ""}/> ${esc(label)}</label>`;
  const step = (text: string) => `<div class="row"><span class="small">${esc(text)}</span><button class="btn small" data-act="remoteOpen">${esc(t("remoteOpenPage"))}</button></div>`;
  let now = "";
  if (r.config.enabled) {
    if (r.error) now = `<p class="small">${esc(r.error === "no-helper" ? t("remoteNoHelper") : t("remoteError", { why: r.error }))}</p>`;
    else if (r.needsLogin) now = step(t("remoteLogin"));
    else if (r.needsHttps) now = step(t("remoteHttps"));
    else if (!r.url) now = `<p class="small muted">${esc(t("remoteStarting"))}</p>`;
    else {
      const add = remotePairing
        ? `<div class="remoteqr">${remotePairing.svg}</div><p class="small">${esc(t("remoteScan", { url: remotePairing.url, code: remotePairing.code }))}</p>`
        : `<button class="btn small" data-act="remotePair">${esc(t("remoteAdd"))}</button>`;
      const phones = r.devices.length
        ? r.devices.map((d) => `<div class="row"><span class="small">${esc(t("remoteDevice", { name: d.name, when: ago(new Date(d.seen).toISOString()) }))}</span><button class="link" data-act="remoteRemove" data-id="${esc(d.id)}">${esc(t("remoteRemove"))}</button></div>`).join("")
        : `<p class="small muted">${esc(t("remoteNoDevices"))}</p>`;
      const pin = `<p class="small">${esc(t(r.hasPin ? "remotePinSet" : "remotePinNone"))}</p>
        <div class="row"><input id="remotePin" type="password" inputmode="numeric" maxlength="8" autocomplete="off" placeholder="${esc(t("remotePinHint"))}"/><button class="btn small secondary" data-act="remotePinSave">${esc(t("remotePinSave"))}</button></div>`;
      now = `<p class="small">${esc(t("remoteReady", { url: r.url }))}</p>${phones}${add}${pin}`;
    }
  }
  return `${box("enabled", t("remoteEnable"))}
    ${r.config.enabled ? `${box("keepAwake", t("remoteAwake"))}${r.config.keepAwake ? box("onlyOnPower", t("remoteOnPower")) : ""}${r.awake ? `<p class="small muted">${esc(t("remoteAwakeNow"))}</p>` : ""}` : ""}
    ${now}`;
}

/** Redraws the phone access part only, so what is being typed elsewhere on the page stays. */
function paintRemote(info: RemoteInfo | undefined): void {
  if (!info) return;
  remoteInfo = info;
  // The code is used up once a new phone appears, and is gone when its time is.
  if (remotePairing && (info.devices.length > remotePairing.devices || Date.now() > remotePairing.until || !info.url)) remotePairing = undefined;
  const paint = (id: string, html: string) => {
    const box = panel.querySelector(id);
    // Left alone while the person is choosing or typing in it.
    if (box && box.innerHTML !== html && !box.contains(document.activeElement)) box.innerHTML = html;
  };
  paint("#remoteBox", remoteHtml());
}

/** Keeps the section current while the settings page is open: signing in and pairing happen elsewhere. */
async function watchRemote(): Promise<void> {
  clearTimeout(remoteTimer);
  if (mode !== "settings") return void (remotePairing = undefined);
  try {
    paintRemote(await api.remoteGet());
  } catch {
    /* tried again shortly */
  }
  remoteTimer = setTimeout(() => void watchRemote(), 2000);
}

function settingsHtml(): string {
  const s = view!.settings;
  const ai = view!.aiFound.length ? view!.aiFound.map(aiName).join(", ") : "";
  const check = (k: keyof Settings, label: string) =>
    `<label class="check"><input type="checkbox" data-set="${k}" ${s[k] ? "checked" : ""}/> ${esc(label)}</label>`;
  const choice = (value: string, now: string | undefined, label: string) => `<option value="${value}" ${now === value ? "selected" : ""}>${esc(label)}</option>`;
  const looks = { system: t("setLookSystem"), light: t("setLookLight"), dark: t("setLookDark") };
  const look = s.appearance === "light" || s.appearance === "dark" ? s.appearance : "system";
  const phones = remoteInfo?.devices.length ?? 0;
  const phone = !remoteInfo ? "" : remoteInfo.config.enabled ? t("sumPhoneOn", { n: phones }) : t("sumOff");
  const auto = (["autoPlace", "notify", "archive", "updates", "autoTitles"] as const).filter((k) => s[k]).length;

  const general = `<label class="field">${esc(t("setLanguage"))}<select data-set="uiLanguage">${choice("auto", s.uiLanguage, t("setLangAuto"))}${choice("tr", s.uiLanguage, "Türkçe")}${choice("en", s.uiLanguage, "English")}</select></label>
    <label class="field">${esc(t("setLook"))}<select data-set="appearance">${choice("system", look, looks.system)}${choice("light", look, looks.light)}${choice("dark", look, looks.dark)}</select></label>
    <label class="field">${esc(t("setCompanyTitle"))}<input type="text" data-set="companyName" maxlength="24" value="${esc(s.companyName ?? "")}" placeholder="${esc(t("obCompanyHint"))}" spellcheck="false"/></label>
    ${more("general", `${t("setLookWhy")} ${t("setCompanyWhy")}`)}`;

  const tools = `<div class="row"><span class="status ${s.connected ? "working" : ""}">${esc(s.connected ? t("connectIsOn") : t("connectIsOff"))}</span>
      <button class="btn small ${s.connected ? "secondary" : ""}" data-act="${s.connected ? "disconnect" : "connect"}" ${view!.busy ? "disabled" : ""}>${esc(s.connected ? t("connectOff") : t("connectOn"))}</button>
      ${s.connected ? `<button class="btn small secondary" data-act="connectTest" ${view!.busy ? "disabled" : ""}>${esc(t("connTest"))}</button>` : ""}</div>
    ${s.connected ? connCheckHtml() : ""}
    ${more("connect", s.connected ? `${t("connectWhy")} ${t("connTestWhy")}` : t("connectWhy"))}
    <h4>${esc(t("setAi"))}</h4>
    <label class="check"><input type="radio" name="ai" data-set="aiSource" value="subscription" ${s.aiSource === "subscription" ? "checked" : ""}/> ${esc(ai ? t("setAiSub", { ai }) : t("setAiSubNone"))}</label>
    <label class="check"><input type="radio" name="ai" data-set="aiSource" value="none" ${s.aiSource === "none" ? "checked" : ""}/> ${esc(t("setAiNone"))}</label>
    ${view!.aiFound.length > 1 ? `<label class="field">${esc(t("setAiTool"))}<select data-set="aiTool">${choice("", s.aiTool ?? "", t("setAiAuto"))}${view!.aiFound.map((id) => choice(esc(id), s.aiTool, aiName(id))).join("")}</select></label>` : ""}`;

  const manager = `${check("autoStart", t("setAutoStart"))}${more("manager", t("setAutoStartWhy"))}`;
  const remote = `<div id="remoteBox">${remoteHtml()}</div>${more("remote", t("remoteWhy"))}`;
  const chores = `${check("autoPlace", t("setAuto"))}${check("notify", t("setNotify"))}${check("archive", t("setArchive"))}${check("autoTitles", t("setAutoTitles"))}${check("updates", t("setUpdates"))}${updateCheckHtml()}`;
  const data = `<label class="field">${esc(t("setVaultPath"))}<input type="text" data-set="vaultPath" value="${esc(s.vaultPath ?? "")}" placeholder="${esc(t("setVaultDefault"))}" spellcheck="false"/></label>
    <div class="row"><button class="link" data-act="openObsidian">${esc(t("setOpenObsidian"))}</button><button class="link" data-act="openArchive">${esc(t("setOpenArchive"))}</button><button class="link" data-act="openData">${esc(t("setOpenData"))}</button></div>
    ${more("data", `${t("setVaultWhy")} ${t("setPrivacy")}`)}
    <button class="btn small secondary danger" data-act="reset">${esc(t("setReset"))}</button>`;

  return `<button class="back" data-act="home">${esc(t("back"))}</button><h2>${esc(t("setTitle"))}</h2>
    ${fold("set-general", t("secGeneral"), [look === "system" ? looks.system : looks[look], s.companyName].filter(Boolean).join(" · "), general)}
    ${fold("set-ai", t("secTools"), s.connected ? t("connectIsOn") : t("connectIsOff"), tools)}
    ${fold("set-manager", t("secManager"), t(s.autoStart ? "sumStartsNow" : "sumStartsByHand"), manager)}
    ${fold("set-phone", t("remoteTitle"), phone, remote)}
    ${fold("set-chores", t("setAutoTitle"), t("sumOn", { n: auto, all: 4 }), chores)}
    ${fold("set-data", t("secData"), t("sumLocal"), data)}`;
}

let themeKey = "";
let lastPage = "";

/** The newcomer explanation on the home page, until dismissed. Stored per computer. */
function introSeen(): boolean {
  try {
    return localStorage.getItem("crewroom.intro") === "1";
  } catch {
    return false;
  }
}

/** Applies the chosen theme to the office and tints the interface to match. */
function applyTheme(): void {
  const s = view?.settings;
  const key = JSON.stringify([s?.theme, s?.themeCustom]);
  if (key === themeKey) return;
  themeKey = key;
  const p = setTheme(s?.theme, s?.themeCustom ?? {});
  const root = document.documentElement.style;
  root.setProperty("--accent", p.accent);
  root.setProperty("--accent-dark", shade(p.accent, -0.25));
  root.setProperty("--office", p.floorA);
  lastHtml = "";
}

const previews = new Map<string, string>();

/** A small picture of a theme: one staff desk, someone on the couch. Returns an image URL. */
function themePreview(id: string): string {
  const keep = view?.settings;
  const custom = id === keep?.theme ? keep.themeCustom : {};
  const key = JSON.stringify([id, custom, view?.lang]);
  const hit = previews.get(key);
  if (hit) return hit;
  setTheme(id, custom);
  const w = 200, h = 118;
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const c = canvas.getContext("2d")!;
  c.imageSmoothingEnabled = false;
  const member = (mid: string, presence: string, staff: boolean, name: string) => ({
    id: mid, name, role: "", profile: staff ? { rules: [], notes: "", approvedAt: "" } : undefined,
    activity: { presence }, helpers: 0, sessions: [],
  });
  const state = {
    members: [member("preview-a", "working", true, "ADA"), member("preview-b", "off", false, "x"), member("preview-c", "off", true, "y")],
    visitors: [],
  } as unknown as Parameters<typeof draw>[3];
  draw(c, w, h, state, undefined, 1200);
  setTheme(keep?.theme, keep?.themeCustom ?? {});
  const url = canvas.toDataURL();
  previews.set(key, url);
  return url;
}

function themeHtml(): string {
  const s = view!.settings;
  const { palette } = currentTheme();
  const card = (th: (typeof THEMES)[number]) => `<button class="themecard ${th.id === s.theme || (!s.theme && th.id === "classic") ? "on" : ""}" data-act="theme" data-theme="${th.id}">
      <img alt="" src="${themePreview(th.id)}"/>
      <b>${esc(th.name[view!.lang])}</b><span class="small muted">${esc(th.blurb[view!.lang])}</span></button>`;
  const cards = CATEGORIES.map((cat) => {
    const list = THEMES.filter((th) => th.category === cat.id);
    return list.length ? `<h3>${esc(cat.name[view!.lang])} (${list.length})</h3><div class="themes">${list.map(card).join("")}</div>` : "";
  }).join("");
  const c = s.themeCustom ?? {};
  const color = (k: keyof ThemeCustom, label: string, now: string) =>
    `<label class="swatch"><input type="color" data-custom="${k}" value="${c[k] ?? now}"/> ${esc(label)}${c[k] ? " ●" : ""}</label>`;
  return `<button class="back" data-act="home">${esc(t("back"))}</button>
    <h2>${esc(t("themeTitle"))}</h2>
    <p class="small muted">${esc(t("themeWhy"))}</p>
    ${cards}
    <h3>${esc(t("themeCustom"))}</h3>
    <p class="small muted">${esc(t("themeCustomWhy"))}</p>
    <div class="swatches">
      ${color("wall", t("themeWall"), palette.wall)}
      ${color("floor", t("themeFloor"), palette.floorA)}
      ${color("furniture", t("themeFurniture"), palette.desk)}
      ${color("accent", t("themeAccent"), palette.accent)}
    </div>
    ${Object.keys(c).length ? `<button class="link" data-act="themeReset">${esc(t("themeReset"))}</button>` : ""}`;
}

function render(force = false): void {
  if (!view) return;
  setLang(view.lang);
  setSceneLanguage(view.lang);
  // The wall sign names the office on screen; the first office goes by the company's name.
  setCompanyName(view.offices?.find((o) => o.current)?.name || view.settings.companyName || "");
  applyTheme();
  document.documentElement.lang = view.lang;
  renderTop();
  renderModal(force);
  if (!view.ready) {
    panel.innerHTML = "";
    closeOver();
    return;
  }
  renderOver(force);
  const focusInPanel = panel.contains(document.activeElement) && /INPUT|TEXTAREA|SELECT/.test(document.activeElement?.tagName ?? "");
  if (!force && (editing || focusInPanel)) return;
  let html: string;
  if (mode === "settings") html = settingsHtml();
  else if (mode === "theme") html = themeHtml();
  else if (mode === "person" && memberById(selected)) html = personHtml(memberById(selected)!);
  else if (mode === "visitor" && visitorKey) html = visitorHtml(visitorKey);
  else html = view.onboarded ? homeHtml() : "";
  if (view.error && !/^busy$/.test(view.error)) html += `<div class="card error small">${esc(explain(view.error))}</div>`;
  if (!force && html === lastHtml) return;
  lastHtml = html;
  // A new page starts at the top; the same page keeps its place while it refreshes.
  const page = `${mode}|${mode === "person" ? selected : mode === "visitor" ? visitorKey : ""}`;
  const scroll = page === lastPage ? panel.scrollTop : 0;
  lastPage = page;
  panel.innerHTML = html;
  panel.scrollTop = scroll;
  paintPortraits(panel);
}

/** Color pickers update the office live while dragging and save when let go. */
function customFrom(el: HTMLInputElement): ThemeCustom {
  return { ...(view?.settings.themeCustom ?? {}), [el.dataset.custom!]: el.value };
}
panel.addEventListener("input", (e) => {
  const el = e.target as HTMLInputElement;
  if (!el.dataset.custom || !view) return;
  view.settings.themeCustom = customFrom(el);
  applyTheme();
});

function panelChange(e: Event): void {
  const el = e.target as HTMLInputElement | HTMLSelectElement;
  if (el instanceof HTMLInputElement && el.dataset.custom) {
    const custom = customFrom(el);
    void act(() => api.setSettings({ themeCustom: custom }));
    return;
  }
  if (el instanceof HTMLInputElement && el.dataset.folder && selected) {
    const id = selected;
    const list = folderInfo.get(id) ?? [];
    const f = list.find((x) => x.path === el.dataset.folder);
    if (f) f.on = el.checked;
    const on = list.filter((x) => x.on).map((x) => x.path);
    void act(() => api.setFolders(id, on)).then(() => toast(el.checked ? t("folderAdded", { folder: f?.label ?? "" }) : t("folderRemoved", { folder: f?.label ?? "" })));
    return;
  }
  if (el.dataset.moveOf) {
    moveTo(el.dataset.moveOf, el.value);
    el.value = "";
    return;
  }
  if (el.dataset.seatOf) {
    const room = roomsNow().find((r) => r.id === el.value);
    seatIn(el.dataset.seatOf, room?.id, () => undefined, () => render(true));
    return;
  }
  if (el.dataset.toolOf && selected) {
    const m = memberById(selected);
    const id = el.value;
    if (m?.profile) m.profile.tool = id;
    void act(() => api.setTool(selected!, id)).then(() => m && toast(t("toolChanged", { name: m.name, tool: toolLabel(id) })));
    return render(true);
  }
  if (el instanceof HTMLInputElement && el.dataset.remote) {
    void act(() => api.remoteSet({ [el.dataset.remote!]: el.checked })).then(paintRemote);
    return;
  }
  const key = el.dataset.set as keyof Settings | undefined;
  if (!key) return;
  const value = el instanceof HTMLInputElement && el.type === "checkbox" ? el.checked : el.value;
  void act(() => api.setSettings({ [key]: value } as Partial<Settings>));
}
panel.addEventListener("change", panelChange);
personOver.addEventListener("change", panelChange);

/** Brings the member's conversation forward in the window it is open in, outside Crewroom. */
function continueOutside(m: MemberView): void {
  void act(() => api.open(m.id)).then((r) => {
    if (!r) return;
    if (r.brief === "sent") return toast(t("briefSent", { name: m.name, tool: toolName(r.tool) }));
    if (r.brief === "open") return toast(t("briefOpen", { name: m.name }));
    if (r.brief === "cannot") return toast(t("briefCannot", { name: m.name, tool: toolName(r.tool) }));
    if (r.action === "resumed") return toast(t("resumed", { tool: toolName(r.tool) }));
    if (r.action === "app") return toast(t("openedApp", { app: r.app ?? toolName(r.tool) }));
    const app = appName(r.app);
    toast(r.front === false ? t("focusedBack", { app }) : t("focused", { app, tab: r.tab ? ` · ${r.tab}` : "" }));
  });
}

function panelClick(e: MouseEvent): void {
  const el = (e.target as HTMLElement).closest<HTMLElement>("[data-act],[data-person]");
  if (!el) return;
  e.preventDefault();
  if (el.dataset.person && !el.dataset.act) return openPerson(el.dataset.person);
  const m = memberById(el.dataset.id ?? selected);
  switch (el.dataset.act) {
    case "home":
      // The card over the desk goes back to the desk; the office pages go back to the office home.
      if (overPerson) return closeOver();
      mode = "home";
      return render(true);
    case "open":
      if (!m) return;
      // "Continue" leads to the conversation at the desk and carries it on there. One that is open in
      // a window outside Crewroom is carried on in that window instead: it comes to the front.
      void act(() => api.current(m.id)).then((c) => {
        if (!c) return;
        if (c.elsewhere) continueOutside(m);
        else {
          if (overPerson) closeOver();
          desk.open(c.key, true);
        }
      });
      return;
    case "theme": {
      const id = el.dataset.theme!;
      if (view) view.settings = { ...view.settings, theme: id, themeCustom: {} };
      render(true);
      void act(() => api.setSettings({ theme: id, themeCustom: {} }));
      return;
    }
    case "introOk":
      try {
        localStorage.setItem("crewroom.intro", "1");
      } catch {
        /* the card just comes back next time */
      }
      return render(true);
    case "remoteOpen":
      return void act(() => api.remoteOpen());
    case "remotePair":
      return void act(() => api.remotePair()).then((p) => {
        if (!p) return;
        remotePairing = { ...p, devices: remoteInfo?.devices.length ?? 0 };
        paintRemote(remoteInfo);
      });
    case "remotePinSave": {
      const box = panel.querySelector<HTMLInputElement>("#remotePin");
      const pin = box?.value ?? "";
      box?.blur();
      return void act(() => api.remoteSetPin(pin)).then((r) => {
        if (!r) return;
        if (box) box.value = "";
        paintRemote(r);
        toast(t("remotePinSaved"));
      });
    }
    case "remoteRemove":
      return void act(() => api.remoteRevoke(el.dataset.id!)).then(paintRemote);
    case "themeReset":
      if (view) view.settings = { ...view.settings, themeCustom: {} };
      render(true);
      void act(() => api.setSettings({ themeCustom: {} }));
      return;
    case "visitor":
      mode = "visitor";
      visitorKey = el.dataset.key;
      peeks.delete(el.dataset.key!);
      return render(true);
    case "openSession":
      if (overPerson) closeOver();
      return desk.open(el.dataset.key!);
    case "leadAdd":
      return void act(() => api.leadAdd()).then((id) => {
        if (id) toast(t("leadAdded", { name: memberById(id)?.name ?? "" }));
      });
    case "leadTalk":
      return talkToLead();
    case "jobStop":
      return void act(() => api.jobStop(el.dataset.id!)).then((r) => r !== undefined && toast(t("jobStopped")));
    case "allChats":
      if (overPerson) closeOver();
      return desk.openMember(el.dataset.id!);
    case "ack":
      if (m) void act(() => api.ack(m.id));
      return;
    case "toggleStart":
      startOpen = !startOpen;
      return render(true);
    case "start":
      if (!m) return;
      startOpen = false;
      // A terminal tool starts in a clean terminal at the desk; a desktop app opens itself.
      if (view?.tools.some((x) => x.id === el.dataset.tool && x.kind === "cli" && x.id !== "ollama")) {
        if (overPerson) closeOver();
        desk.startNew(m.id, el.dataset.tool!);
        return render(true);
      }
      void act(() => api.start(m.id, el.dataset.tool!)).then((r) => {
        const tool = view?.tools.find((x) => x.id === el.dataset.tool)?.label ?? "";
        if (r) toast(r.pasted ? t("startedPaste", { tool }) : r.withRules ? t("startedRules", { tool, name: m.name }) : t("started", { tool }));
        render(true);
      });
      return;
    case "site":
      void act(() => api.openSite(el.dataset.url!));
      return;
    case "handoff":
      if (!m) return;
      selected = m.id;
      mode = "person";
      void act(() => api.handoff(m.id)).then((r) => {
        if (r) handoff = { memberId: m.id, path: r.path, title: r.title, note: r.note, cwd: r.cwd };
        render(true);
      });
      return render(true);
    case "handoffStart":
      if (handoff) void act(() => api.startHandoff(el.dataset.tool!, handoff!.path, handoff!.cwd, handoff!.memberId)).then(() => toast(t("started", { tool: view?.tools.find((x) => x.id === el.dataset.tool)?.label ?? "" })));
      return;
    case "copy":
      if (handoff) void navigator.clipboard.writeText(handoff.note).then(() => toast(t("copied")));
      return;
    case "chooser":
      chooser = chooser === el.dataset.key ? undefined : el.dataset.key;
      return render(true);
    case "move":
      chooser = undefined;
      void act(() => api.moveSession(el.dataset.key!, el.dataset.to!)).then((r) => {
        if (r?.memberId && el.dataset.to === "new") openPerson(r.memberId);
        else {
          if (mode === "visitor") mode = "home";
          render(true);
        }
      });
      return;
    case "sort":
      void act(() => api.sort()).then((r) => r && toast(t("sortedDone", { n: r.assigned })));
      return;
    case "rulesDraft":
      if (!m) return;
      void act(() => api.rulesDraft(m.id)).then((r) => {
        if (r) rulesDraft = { memberId: m.id, rules: r.rules.join("\n"), notes: r.notes, tool: r.tool, traits: [], custom: "" };
        render(true);
      });
      return;
    case "rulesWrite":
      if (!m) return;
      rulesDraft = { memberId: m.id, rules: "", notes: "", traits: [], custom: "" };
      return render(true);
    case "rulesEdit":
      if (m?.profile) rulesDraft = { memberId: m.id, rules: m.profile.rules.join("\n"), notes: m.profile.notes, tool: m.profile.tool, traits: m.profile.persona?.traits ?? [], custom: m.profile.persona?.custom ?? "" };
      return render(true);
    case "folders":
      if (!m) return;
      folderInfo.set(m.id, null);
      render(true);
      void act(() => api.folders(m.id)).then((r) => {
        folderInfo.set(m.id, r ?? []);
        render(true);
      });
      return;
    case "draftTrait":
      if (!rulesDraft) return;
      keepDraftText();
      rulesDraft.traits = toggle(rulesDraft.traits, el.dataset.trait!);
      return render(true);
    case "trait": {
      if (!m?.profile) return;
      const custom = (document.getElementById("pCustom") as HTMLTextAreaElement | null)?.value ?? m.profile.persona?.custom ?? "";
      const traits = toggle(m.profile.persona?.traits ?? [], el.dataset.trait!);
      m.profile.persona = { traits, custom };
      render(true);
      void act(() => api.setPersona(m.id, { traits, custom }));
      return;
    }
    case "charSave": {
      if (!m?.profile) return;
      const custom = (document.getElementById("pCustom") as HTMLTextAreaElement).value;
      void act(() => api.setPersona(m.id, { traits: m.profile!.persona?.traits ?? [], custom })).then(() => toast(t("charSaved", { name: m.name })));
      return;
    }
    case "rulesCancel":
      rulesDraft = undefined;
      return render(true);
    case "rulesSave":
      if (!m) return;
      keepDraftText();
      void act(() =>
        api.rulesSave(m.id, {
          rules: rulesDraft!.rules.split("\n").map((x) => x.replace(/^[-•*]\s*/, "").trim()).filter(Boolean),
          notes: rulesDraft!.notes,
          // Editing the rules of someone already on staff leaves their tool and character alone.
          ...(m.profile ? {} : { tool: rulesDraft!.tool, persona: { traits: rulesDraft!.traits, custom: rulesDraft!.custom } }),
        }),
      ).then(() => {
        rulesDraft = undefined;
        toast(m.profile ? t("rulesUpdated", { name: m.name }) : t("approved", { name: m.name }));
        render(true);
      });
      return;
    case "rulesRemove":
      if (m) void ask(t("rulesRemoveConfirm", { name: m.name }), t("rulesRemove")).then((ok) => ok && act(() => api.rulesRemove(m.id)));
      return;
    case "build":
      void buildFromHistory();
      return;
    case "hire": {
      const value = (id: string) => (document.getElementById(id) as HTMLInputElement | null)?.value.trim() ?? "";
      const name = value("hireName");
      if (!name) return;
      void act(() => api.addMember(name, value("hireRole"), value("hireFolder") || undefined)).then((r) => {
        if (r === undefined) return;
        toast(t("hired", { name }));
        // The fields are emptied by drawing the panel again.
        (document.activeElement as HTMLElement | null)?.blur();
        render(true);
      });
      return;
    }
    case "roomAdd": {
      const name = (document.getElementById("roomName") as HTMLInputElement | null)?.value.trim();
      if (!name) return;
      void act(() => api.addRoom(name)).then((r) => r !== undefined && toast(t("roomOpened", { name })));
      return;
    }
    case "roomEdit":
      roomEditing = el.dataset.room;
      return render(true);
    case "roomCancel":
      roomEditing = undefined;
      return render(true);
    case "roomSave": {
      const name = (document.getElementById("roomRename") as HTMLInputElement | null)?.value.trim();
      const id = el.dataset.room;
      roomEditing = undefined;
      if (!name || !id) return render(true);
      void act(() => api.renameRoom(id, name));
      return;
    }
    case "roomRemove": {
      const room = roomsNow().find((r) => r.id === el.dataset.room);
      if (room) void ask(t(room.locked ? "roomCloseLockedConfirm" : "roomCloseConfirm", { name: room.name }), t("roomClose")).then((ok) => ok && act(() => api.removeRoom(room.id)));
      return;
    }
    case "roomsOpen":
      void act(async () => {
        for (const r of roomsNow().filter((r) => r.locked)) await api.lockRoom(r.id, false);
        await api.setSettings({ roomsNotice: false });
      });
      return;
    case "floorReset":
      void ask(t("floorResetConfirm"), t("floorResetOk")).then((ok) => ok && act(() => api.saveFloor(null)));
      return;
    case "roomsKeep":
      void act(() => api.setSettings({ roomsNotice: false }));
      return;
    case "roomLock": {
      const room = roomsNow().find((r) => r.id === el.dataset.room);
      if (room) void act(() => api.lockRoom(room.id, !room.locked)).then((r) => r !== undefined && toast(t(room.locked ? "roomUnlocked" : "roomLockedNow", { name: room.name })));
      return;
    }
    case "roomNotes":
      if (el.dataset.room) void act(() => api.roomNotes(el.dataset.room!));
      return;
    case "workAdd": {
      if (!m) return;
      const input = document.getElementById("workPath") as HTMLInputElement | null;
      const p = input?.value.trim();
      if (!p) return;
      const next = [...(workInfo.get(m.id) ?? []), p];
      void act(() => api.setWorkFolders(m.id, next)).then((r) => {
        if (r === undefined) return;
        workInfo.delete(m.id);
        toast(t("workSaved"));
        render(true);
      });
      return;
    }
    case "workRemove": {
      if (!m) return;
      const next = (workInfo.get(m.id) ?? []).filter((_, i) => String(i) !== el.dataset.i);
      void act(() => api.setWorkFolders(m.id, next)).then((r) => {
        if (r === undefined) return;
        workInfo.delete(m.id);
        render(true);
      });
      return;
    }
    case "toggleMore":
      moreOpen = !moreOpen;
      return render(true);
    case "edit":
      editing = true;
      return render(true);
    case "cancelEdit":
      editing = false;
      return render(true);
    case "saveEdit":
      if (!m) return;
      editing = false;
      void act(() => api.updateMember(m.id, { name: $<HTMLInputElement>("eName").value, role: $<HTMLInputElement>("eRole").value, summary: $<HTMLTextAreaElement>("eSummary").value }));
      return;
    case "merge": {
      if (!m) return;
      const into = $<HTMLSelectElement>("mergeTarget").value;
      const doMerge = () =>
        void act(() => api.mergeMember(m.id, into)).then(() => {
          mode = "home";
          render(true);
        });
      const target = memberById(into);
      const lock = lockedRoomOf(m);
      if (lock && (!target || lockedRoomOf(target)?.id !== lock.id)) void ask(t("lockedMergeConfirm", { name: m.name, room: lock.name }), t("merge")).then((ok) => ok && doMerge());
      else doMerge();
      return;
    }
    case "remove":
      if (m) {
        const lock = lockedRoomOf(m);
        const words = lock ? t("lockedRemoveConfirm", { name: m.name, room: lock.name }) : t(isLead(m) ? "leadRemoveConfirm" : "removeConfirm", { name: m.name });
        void ask(words, t("removePerson")).then((ok) => {
          if (!ok) return;
          void act(() => api.removeMember(m.id)).then(() => {
            mode = "home";
            render(true);
          });
        });
      }
      return;
    case "hide":
      {
        const key = el.dataset.key!;
        removeTalk(key);
      }
      return;
    case "connect":
      void act(() => api.connect(true)).then((r) => {
        if (!r) return;
        const ok = r.filter((x) => x.ok).map((x) => view?.tools.find((tl) => tl.id === x.tool)?.label ?? x.tool);
        codexConnected = r.some((x) => x.ok && x.tool === "codex");
        toast(ok.length ? t("connectDone", { tools: ok.join(", ") }) : t("connectFailed"));
        render(true);
      });
      return;
    case "connectTest":
      void act(() => api.connectTest());
      return;
    case "disconnect":
      void act(() => api.connect(false));
      return;
    case "openArchive":
      return void act(() => api.openArchive());
    case "openObsidian":
      return void act(() => api.openObsidian());
    case "openData":
      return void act(() => api.openData());
    case "updateCheck":
      updateLook = { busy: true };
      render(true);
      return void api
        .updateCheck()
        .then((r) => (updateLook = { latest: !r.version }))
        .catch((e) => (updateLook = { error: explain(e) }))
        .then(() => render(true));
    case "updateInstall":
      updating = true;
      render(true);
      return void act(() => api.updateInstall()).then(() => {
        updating = false;
        render(true);
      });
    case "reset":
      void ask(t((view?.offices?.length ?? 0) > 1 ? "setResetOffice" : "setResetConfirm"), t("setReset")).then((ok) => {
        if (!ok) return;
        obStep = 1;
        mode = "home";
        void act(() => api.reset());
      });
      return;
  }
}
panel.addEventListener("click", panelClick);
// A section stays as the person left it when the panel is drawn again.
panel.addEventListener("toggle", (e) => {
  const d = e.target as HTMLDetailsElement;
  if (d.dataset.fold) folds.set(d.dataset.fold, d.open);
}, true);
personOver.addEventListener("click", panelClick);
// A click on the dim around the card puts it away; Escape does the same.
personOver.addEventListener("click", (e) => {
  if (e.target === personOver) closeOver();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && overPerson && !document.querySelector(".askback")) closeOver();
});

/** Who sits where: when it changes, the floor is laid out again. */
const seating = (v?: View) => JSON.stringify([v?.floor, (v?.rooms ?? []).map((r) => r.id), (v?.office?.members ?? []).map((m) => `${(m as unknown as { room?: string }).room ?? ""}${(m as unknown as { lead?: boolean }).lead ? "*" : ""}`)]);

function apply(v: View): void {
  const before = seating(view);
  view = v;
  setAgentInfo(Object.fromEntries((v.traits ?? []).map((x) => [x.id, x.sign])), v.toolNames ?? {});
  setRooms(v.rooms ?? []);
  setFloor(v.floor);
  setVisits(
    (v.visits ?? []).map((x) =>
      x.to
        ? { at: x.at, from: x.from, room: x.room ?? "", to: x.to, id: x.id, ask: true, done: !!(x.answer || x.failed), failed: !!x.failed, reading: false, text: x.answer ?? (x.failed ? t("askFailedShort") : (x.ask ?? "")) }
        : { at: x.at, from: x.from, room: x.room ?? "", text: x.read ? (chatTitle(x.read) ?? "") : x.query ? `"${x.query}"` : "", reading: !!x.read },
    ),
  );
  setJobs(v.jobs ?? []);
  if (seating(v) !== before) {
    resize();
    // The "no room for a desk" warning follows who sits where.
    window.setTimeout(() => editor.refresh(), 200);
  }
  render();
  renderJobs();
  desk.update();
}

api.onUpdate(apply);
// Terminals inside Crewroom close with it, so closing asks first while any is running.
api.onClose(async () => {
  const n = desk.running();
  return !n || ask(t("closeRunning", { n }), t("closeAnyway"));
});
api.onSelect((id) => openPerson(id));
window.addEventListener("resize", resize);
new ResizeObserver(resize).observe($("officeWrap"));
resize();
void api.get().then(apply);
requestAnimationFrame(frame);

// The browser's own right-click menu (Reload, Inspect…) does not belong in the app; text fields keep copy and paste.
document.addEventListener("contextmenu", (e) => {
  const el = e.target as HTMLElement | null;
  if (!el?.closest("input, textarea")) e.preventDefault();
});
