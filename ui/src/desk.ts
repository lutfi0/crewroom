// The desk: every conversation in one list, and the one that is open read as a chat.
// The text comes from the tool's own history file, so it works for conversations running in any
// terminal or app, and keeps working when a tool changes how its screen looks.
//
// A conversation can also be carried on here: its tool then runs in a terminal inside Crewroom.
// That terminal is the real thing and one key away; the chat is the same conversation read from
// the tool's history, and what is typed under it is typed into that terminal.
import type { MemberView } from "@crewroom/core";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { ago, t, toolName, where } from "./i18n.js";
import { portrait, toolColor } from "./office.js";
import { trimUrl, wireLinks } from "./termlinks.js";

export interface DeskRow {
  key: string;
  tool: string;
  memberId?: string | null;
  title: string;
  folder?: string | null;
  origin?: string | null;
  startedAt?: string | null;
  lastAt?: string | null;
  userMessages: number;
  assistantMessages: number;
  tokens?: number | null;
  models: string[];
  /** Changes whenever the conversation does. */
  stamp: string;
  /** Open in some window right now, as far as its tool says. */
  live?: boolean;
  /** Open in a terminal inside Crewroom. */
  here?: boolean;
  /** How it stands right now: working, waiting (it asked something), done (it reported back) or off. */
  state?: string;
  /** At rest, but it moved within the last day and the person has not said they are done with it. */
  recent?: boolean;
  /** Started here a moment ago: its tool has not written a history yet, so there is only its terminal. */
  isNew?: boolean;
}
/** A tool a new conversation can be started in. */
export interface DeskTool { id: string; label: string }
/** One thing the tool did while answering. `path` is the file it touched, when there is one. */
export interface DeskStep { name: string; what?: string; path?: string }
/** A picture in the conversation: a file on this computer, or the picture itself as a data address. */
/** A picture of a conversation: a file (`inline`: one Crewroom wrote out of the history), or the picture itself. */
export interface DeskPicture { path?: string; data?: string; inline?: boolean }
/** `id` tells one terminal of a conversation from an earlier one of the same conversation. */
export interface TermJoin { replay: string; end: number; fresh: boolean; id?: number }
export interface TermData { key: string; data: string; end: number; id?: number }
export interface TermApi {
  open(key: string, cols: number, rows: number): Promise<TermJoin>;
  write(key: string, data: string): Promise<unknown>;
  resize(key: string, cols: number, rows: number): Promise<unknown>;
  close(key: string): Promise<unknown>;
  onData(fn: (e: TermData) => void): void;
  onExit(fn: (e: { key: string; id?: number }) => void): void;
  /** A new conversation's terminal got its real key. */
  onMoved(fn: (e: { from: string; to: string }) => void): void;
}
export interface DeskTurn { role: string; text: string; steps?: DeskStep[]; pictures?: DeskPicture[] }
export interface DeskTalk { key: string; stamp: string; total: number; from: number; turns: DeskTurn[] }

export interface DeskDeps {
  list(): Promise<DeskRow[]>;
  /** The latest `latest` messages of a conversation (all of them with `all`). */
  read(key: string, all?: boolean, latest?: number): Promise<DeskTalk>;
  members(): MemberView[];
  /** Whether the app is past loading and the first-run steps. */
  ready(): boolean;
  explain(e: unknown): string;
  toast(text: string): void;
  term: TermApi;
  /** A picture file as a data address; nothing when it is gone or too large. */
  picture(path: string): Promise<string | null | undefined>;
  /** Shows a file in the file manager. */
  reveal(path: string): void;
  /** Says the person has dealt with what these conversations asked or reported. */
  ack(keys: string[]): Promise<unknown>;
  /** Continues the conversation in a window of its own, outside Crewroom. */
  resume(key: string): void;
  /** The terminal tools a new conversation can be started in: for this member, or for nobody yet. */
  tools(memberId?: string): DeskTool[];
  /** Starts a job the manager asked for, in a terminal here, and says which key it is listed under. */
  jobStart?(id: string, cols: number, rows: number): Promise<{ key: string; pasted?: boolean }>;
  /** Starts a new conversation in a clean terminal here and says which key it is listed under. */
  newTerm(memberId: string | undefined, tool: string, cols: number, rows: number, cwd?: string): Promise<{ key: string; pasted?: boolean }>;
  /** The folders a member's conversations were opened in, the one used last first. */
  folders?(memberId: string): Promise<{ path: string; label: string }[]>;
  /** Asks, then takes the conversation out of Crewroom. */
  remove(key: string): void;
  /** Hands the conversation to another member, a new one, or nobody. */
  move(key: string, to: string): void;
  /** Names the conversation in Crewroom; an empty name gives it back its own. */
  rename?(key: string, title: string): Promise<unknown>;
  /** Who the conversation can be handed to: members that take its tool, without its current owner. */
  moveOptions(key: string, current?: string): { id: string; name: string; role: string }[];
  /** Sorts the conversations that belong to nobody into jobs. */
  sort(): void;
  /** How many conversations are waiting to be sorted. */
  pending(): number;
  openPerson(id: string): void;
  onToggle(open: boolean): void;
  /** Carries a member's job on in another AI tool, when theirs hit its usage limit. */
  handoff?(memberId: string): void;
  /** Shows the conversation's terminal in a window of its own, or brings that window forward. */
  popout?(key: string, title: string): void;
  /** Closes that window; the terminal comes back to the desk. */
  popin?(key: string): void;
  /** Called with the conversations whose terminal is in a window of its own, whenever that changes. */
  onPopped?(fn: (keys: string[]) => void): void;
  /** Opens a web link in the person's browser. */
  openLink?(url: string): void;
}

export interface Desk {
  /** Shows the desk, on this conversation when one is given; `start` also carries it on in its terminal here. */
  open(key?: string, start?: boolean): void;
  /** How many conversations are at work, waiting for the person or just finished. */
  counts(): Record<string, number>;
  /** Asks who, with what and where, then starts it; nobody is picked. The office stays behind until Start. */
  newTalk(): void;
  /** Starts a new conversation in a clean terminal here, for a member or for nobody yet, and shows it. */
  startNew(memberId: string | undefined, tool: string): void;
  /** Starts a job the manager asked for, in its worker's terminal here, and shows it. */
  startJob(id: string, memberId: string): Promise<boolean>;
  /** Shows the desk with one member's conversations unfolded. */
  openMember(id: string): void;
  close(): void;
  toggle(): void;
  isOpen(): boolean;
  /** Called when the app has fresh data. */
  update(): void;
  /** How many terminals are running inside Crewroom. */
  running(): number;
}

/** A terminal inside Crewroom and what the window knows about it. */
interface Tm {
  /** The conversation it belongs to. A new conversation's changes once, to its real key. */
  key: string;
  x: Terminal;
  fit: FitAddon;
  el: HTMLDivElement;
  /** Drawn on the page (a terminal can run before anyone looks at it). */
  mounted: boolean;
  /** Its tool is running and this window is receiving its output. */
  alive: boolean;
  joining?: Promise<boolean>;
  /** How much of the output has been drawn. */
  seen: number;
  /** Output that arrived while joining. */
  queue: TermData[];
  lastOut: number;
  /** Which terminal of the conversation this is, as the app numbers them. */
  id?: number;
  /** When its tool closed. */
  endedAt?: number;
}

/** A message typed in the chat that the tool's history does not show yet. */
interface Unseen {
  text: string;
  /** How many messages the history had when it was sent. */
  total: number;
  at: number;
  /** How many the history had when the message was typed into the tool; unset until then. */
  typedTotal?: number;
}

/** Conversations shown per person before "more" is asked for. */
const PER_GROUP = 8;
/** Messages longer than this start folded. */
const LONG_TURN = 2500;
/** Conversations whose text is kept in memory. */
const KEEP_TALKS = 4;
/** Messages a conversation opens with; scrolling back brings this many more at a time. */
const FIRST_TURNS = 40;
const MORE_TURNS = 60;
/** A conversation not shown as a chat for this long is let go; it is read again when it is shown. */
const FORGET_MS = 60_000;
/** Picture copies kept in the window at most; the rest are fetched again when shown. */
const MAX_PICS = 80;
/** Pictures of a conversation shown by themselves, newest first; earlier ones are shown on a click. */
const SHOWN_PICS = 24;
/** A tool that has turned its input box on is given this long to finish drawing it. */
const READY_MS = 1000;
/** A tool that never says its input box is on is taken to be waiting for input after printing nothing for this long. */
const QUIET_MS = 6000;
/** A reading of a conversation that takes longer than this is given up, so the next one can start. */
const READ_MS = 15_000;
/** After a tool closed, the app's list may still call its terminal open for this long. */
const ENDED_MS = 5000;
/** How long a tool gets to start before a message is typed into it anyway. */
const START_MS = 25_000;
/** A sent message that has not shown up in the history after this long is reported. */
const UNSEEN_MS = 90_000;
/** How often an open chat is read again while its terminal runs here. */
const FOLLOW_MS = 2000;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const WINDOWS = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);
const NOBODY = "-";
/** Conversations listed as finished a while ago before "more" is asked for. */
const PER_RECENT = 5;
/** Steps listed when an answer's steps are opened. */
const MAX_STEPS = 60;
const PREF = "crewroom.deskView";
/** The view each conversation was last left in, kept across restarts. */
const MODES = "crewroom.deskModes";
const MAX_MODES = 400;
const TABS = "crewroom.deskTabs";
const PINS = "crewroom.deskPins";
/** Conversations kept open as tabs above the chat. */
const MAX_TABS = 8;
/** A tool's screen has to stay still this long before a question on it is shown in the chat. */
const ASK_QUIET_MS = 600;
/** Options listed in the command palette. */
const PALETTE_ROWS = 12;

/** A question a tool put on its screen with a list of answers to pick from (a permission prompt and the like). */
export interface Choice {
  /** What the tool asks, as it says it: the lines above the answers. */
  lines: string[];
  options: string[];
  /** The answer the tool's cursor is on, so the right one can be reached with the arrow keys. */
  marked: number;
}

const EDGE = /^[\s│┃|╭╮╰╯─━┌┐└┘]+|[\s│┃|╭╮╰╯─━┌┐└┘]+$/g;
const RULE = /^[\s│┃|╭╮╰╯─━┌┐└┘═]{4,}$/;
const OPTION = /^(?:([❯›>▶➜→●▸])\s*)?(\d)[.)]\s+(\S.{0,100})$/;

/**
 * The question a tool is waiting on, read off the bottom of its screen: a numbered list of answers, one of
 * them under the tool's cursor (❯, ›, >). An answer the AI wrote as a numbered list has no cursor, so it is
 * not taken for one. Nothing when the screen holds no such list.
 */
export function choiceOnScreen(screen: string[]): Choice | undefined {
  const raw = screen.map((l) => l.replace(/\s+$/, ""));
  const lines = raw.map((l) => l.replace(EDGE, ""));
  let end = lines.length;
  while (end > 0 && !lines[end - 1]) end--;
  // The answers stand at the bottom; a line or three of hints may follow them.
  let lastAt = -1;
  for (let i = end - 1; i >= Math.max(0, end - 5); i--) {
    if (OPTION.test(lines[i]!)) {
      lastAt = i;
      break;
    }
  }
  if (lastAt < 0) return undefined;
  const found: { n: number; text: string; mark: boolean }[] = [];
  let i = lastAt;
  // What is left of an answer too long for one line; it is met before the answer it belongs to.
  let more = "";
  while (i >= 0) {
    const m = OPTION.exec(lines[i]!);
    if (m) {
      found.unshift({ n: Number(m[2]), text: `${m[3]!.trim()}${more}`, mark: !!m[1] });
      more = "";
      i--;
      continue;
    }
    // An answer too long for one line goes on below it.
    if (lines[i] && i > 0 && OPTION.test(lines[i - 1]!) && found.length) {
      more = ` ${lines[i]!.trim()}${more}`;
      i--;
      continue;
    }
    break;
  }
  if (found.length < 2 || found.some((o, k) => o.n !== k + 1)) return undefined;
  const marked = found.findIndex((o) => o.mark);
  if (marked < 0) return undefined;
  const asked: string[] = [];
  for (let k = i; k >= 0 && asked.length < 6 && k > i - 10; k--) {
    if (RULE.test(raw[k]!)) break;
    if (lines[k]) asked.unshift(lines[k]!.trim());
  }
  return { lines: asked, options: found.map((o) => o.text), marked };
}

const loadList = (name: string): string[] => {
  try {
    const v = JSON.parse(localStorage.getItem(name) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
};
const saveList = (name: string, list: Iterable<string>) => {
  try {
    localStorage.setItem(name, JSON.stringify([...list]));
  } catch {
    /* kept until Crewroom closes */
  }
};
/** Conversations that need the person come before the ones still at work, then the finished ones. */
const STATE_ORDER: Record<string, number> = { waiting: 0, working: 1, done: 2 };
const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;

/** The colour of the tool a conversation is in: tools are coloured by the name they start with. */
const STARTS_AS: Record<string, string> = { "claude-code": "claude", antigravity: "agy", "gemini-cli": "gemini", zcode: "zcode-app" };
const colorOf = (tool: string) => toolColor(STARTS_AS[tool] ?? tool);

const esc = (s: unknown) => String(s ?? "").replace(/[&<>"']/g, (ch) => `&#${ch.charCodeAt(0)};`);
const fold = (s: string) => s.toLocaleLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/ı/g, "i");

function compact(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}K`;
  return String(n);
}

/** Inline marks of an already escaped line: `code` and **bold**. */
function inline(escaped: string): string {
  return escaped
    .replace(/`([^`\n]+)`/g, "<code>$1</code>")
    .replace(/\*\*([^*\n]+)\*\*/g, "<b>$1</b>")
    .replace(/https?:\/\/[^\s<>]+/g, (m) => {
      // The text is escaped already: an entity at the end (a quote) closes the sentence, not the address.
      const url = trimUrl(m.replace(/(&#\d+;)+$/, ""));
      return `<button class="link turn-url" data-act="link" data-url="${url}" title="${url}">${url}</button>${m.slice(url.length)}`;
    });
}

/** An answer as HTML: code blocks, inline code, bold and headings. Everything else stays as typed. */
export function answerHtml(src: string): string {
  return src
    .split("```")
    .map((part, i) => {
      if (i % 2 === 0) {
        const text = part.replace(/^\n+|\n+$/g, "");
        return text ? `<div class="turn-t">${inline(esc(text)).replace(/^#{1,6} (.*)$/gm, "<b>$1</b>")}</div>` : "";
      }
      // The first line of a code block names its language when it is one short word.
      const nl = part.indexOf("\n");
      const first = nl >= 0 ? part.slice(0, nl).trim() : "";
      const code = nl >= 0 && /^[\w+#.-]{0,20}$/.test(first) ? part.slice(nl + 1) : part;
      return `<pre><code>${esc(code.replace(/\n$/, ""))}</code></pre>`;
    })
    .join("");
}

export function initDesk(d: DeskDeps): Desk {
  const root = document.getElementById("desk")!;
  root.innerHTML = `<aside id="deskRail"><div class="rail-top"><div class="rail-row"><input id="deskSearch" type="search" spellcheck="false" autocomplete="off"/><button id="deskNew" class="btn small"></button></div><select id="deskTools" class="rail-pick" hidden></select></div><div id="deskList"></div></aside>
    <div id="deskMain"><div id="deskTabs" class="desk-tabs" role="tablist" hidden></div><div id="deskHead" class="desk-head"></div><div id="deskBody" class="desk-body"></div><div id="deskTerm" class="desk-term" hidden></div><div id="deskFoot" class="desk-foot"></div></div>`;
  const search = document.getElementById("deskSearch") as HTMLInputElement;
  const listEl = document.getElementById("deskList")!;
  const toolsEl = document.getElementById("deskTools") as HTMLSelectElement;
  const newBtn = document.getElementById("deskNew") as HTMLButtonElement;
  const ncEl = document.createElement("div");
  ncEl.className = "nc-back";
  ncEl.hidden = true;
  document.body.append(ncEl);
  /** The new-conversation window, while it is open: who it is for ("" for nobody yet), the tool and the folder. */
  let nc: { who: string; tool: string; dir: string; other: string } | undefined;
  /** Folders per member, fetched once when the new-conversation window first needs them. */
  const dirsOf = new Map<string, { path: string; label: string }[] | null>();
  /** The conversation whose "move" chooser is open under its title. */
  let moveFor: string | undefined;
  const headEl = document.getElementById("deskHead")!;
  const bodyEl = document.getElementById("deskBody")!;
  const footEl = document.getElementById("deskFoot")!;
  const termEl = document.getElementById("deskTerm")!;
  // Scrolling to the top of a conversation brings its earlier messages.
  bodyEl.addEventListener("scroll", () => {
    if (bodyEl.scrollTop < 120) more();
  });
  const tabsEl = document.getElementById("deskTabs")!;
  /** Conversations open as tabs, in the order they were opened. */
  let tabs: string[] = loadList(TABS).slice(0, MAX_TABS);
  /** Conversations the person keeps at the top of the list. */
  const pins = new Set(loadList(PINS));
  /** Conversations whose terminal is in a window of its own. */
  let popped = new Set<string>();
  /** The conversation whose "more" menu is open. */
  let menuFor: string | undefined;
  /** The conversation being named by hand, and what has been typed so far. */
  let renaming: string | undefined;
  let renameText = "";
  /** The conversation whose list of touched files is open. */
  let filesFor: string | undefined;
  /** When a question on a tool's screen was answered from the chat, by key: it stays hidden until the tool prints again. */
  const answeredAt = new Map<string, number>();
  let askTimer = 0;

  let on = false;
  let rows: DeskRow[] = [];
  let listed = false;
  let listing = false;
  let openKey: string | undefined;
  let query = "";
  /** The one AI tool whose conversations are listed; all of them when unset. */
  let onlyTool: string | undefined;
  let lastTools = "";
  /** Keys in the order the list shows them, for moving up and down. */
  let order: string[] = [];
  /** The next drawing of the chat starts at its end. */
  let jump = false;
  const talks = new Map<string, DeskTalk>();
  const errors = new Map<string, string>();
  const reading = new Set<string>();
  /** How many of a conversation's latest messages are wanted: grows as the person scrolls back. */
  const wanted = new Map<string, number>();
  /** When each conversation was last on screen as a chat. */
  const shownAt = new Map<string, number>();
  /** Where the person was reading when earlier messages were asked for, to stay there once they come. */
  let anchor: { key: string; height: number; top: number } | undefined;

  /** Asks for earlier messages of the open conversation, keeping the reading place. */
  function more(): void {
    const talk = openKey ? talks.get(openKey) : undefined;
    if (!openKey || !talk || talk.from === 0 || reading.has(openKey)) return;
    wanted.set(openKey, talk.turns.length + MORE_TURNS);
    anchor = { key: openKey, height: bodyEl.scrollHeight, top: bodyEl.scrollTop };
    void load(openKey);
  }

  /** Lets go of conversations not shown as a chat for a while, and of pictures when no chat is shown. */
  function forget(): void {
    const now = Date.now();
    const chatKey = openKey && !showsTerm(openKey) ? openKey : undefined;
    if (chatKey) shownAt.set(chatKey, now);
    for (const key of [...talks.keys()]) {
      if (key === chatKey || now - (shownAt.get(key) ?? 0) < FORGET_MS || unseen.has(key)) continue;
      talks.delete(key);
      wanted.delete(key);
      shownAt.delete(key);
      for (const p of [...wantedPics]) if (p.startsWith(`${key}#`)) wantedPics.delete(p);
    }
    if (!talks.size) pics.clear();
  }
  const closed = new Set<string>([NOBODY]);
  const fullGroups = new Set<string>();
  const unfolded = new Set<string>();
  const terms = new Map<string, Tm>();
  /** The view each conversation was last left in: true for the terminal, false for the chat. Kept on
   * this computer, so a conversation opens again the way it was left, after a restart too. */
  const modeOf = new Map<string, boolean>();
  try {
    for (const [k, v] of Object.entries(JSON.parse(localStorage.getItem(MODES) ?? "{}") as Record<string, boolean>)) modeOf.set(k, v === true);
  } catch {
    /* nothing remembered */
  }
  function remember(key: string, term: boolean): void {
    modeOf.delete(key);
    modeOf.set(key, term);
    for (const k of modeOf.keys()) {
      if (modeOf.size <= MAX_MODES) break;
      modeOf.delete(k);
    }
    try {
      localStorage.setItem(MODES, JSON.stringify(Object.fromEntries(modeOf)));
    } catch {
      /* remembered until Crewroom closes */
    }
  }
  /** The view a conversation opens in: the terminal, unless the person last chose the chat. */
  let preferTerm = true;
  try {
    preferTerm = localStorage.getItem(PREF) !== "chat";
  } catch {
    /* the terminal stays the default */
  }
  const isTerm = (key: string) => modeOf.get(key) ?? preferTerm;
  /** Conversations whose tool the person asked to run here. Looking at one never starts it. */
  const wantStart = new Set<string>();
  /** The conversation's tool is running here, or about to. */
  const runsHere = (key: string) => {
    const tm = terms.get(key);
    return !!(tm?.alive || tm?.joining) || wantStart.has(key);
  };
  /** A conversation is shown as its terminal only while its tool runs here; otherwise it is read as a chat. */
  const showsTerm = (key: string) => runsHere(key) && isTerm(key);
  const openSteps = new Set<string>();
  const zoomed = new Set<string>();
  /** Small copies of picture files already fetched (null: not there any more), oldest first. */
  const pics = new Map<string, string | null>();
  const drafts = new Map<string, string>();
  /** Messages typed here that the tool's history does not show yet. */
  const unseen = new Map<string, Unseen>();
  /** Terminals whose tool has closed, by the app's number for them. */
  const gone = new Set<number>();
  const last = { list: "", head: "", body: "", foot: "", tabs: "" };

  const rowOf = (key?: string) => rows.find((r) => r.key === key);
  const memberOf = (r?: DeskRow) => (r?.memberId ? d.members().find((m) => m.id === r.memberId) : undefined);

  /** How the conversation stands right now; nothing for one that is at rest. */
  function presenceOf(r: DeskRow): string | undefined {
    return r.state && r.state in STATE_ORDER ? r.state : undefined;
  }

  function paint(el: HTMLElement): void {
    el.querySelectorAll<HTMLImageElement>("img[data-portrait]").forEach((img) => {
      img.src = portrait(img.dataset.portrait!, { agent: img.dataset.agent === "1" });
    });
  }

  // ---------- list ----------

  function matches(r: DeskRow, q: string): boolean {
    const m = memberOf(r);
    return fold([r.title, r.folder ?? "", toolName(r.tool), m?.name ?? "", m?.role ?? ""].join(" ")).includes(q);
  }

  const stateText = (p?: string) => (p === "working" ? t("working") : p === "waiting" ? t("waiting") : p === "done" ? t("doneTitle") : "");

  /** The person can say "done with this": it asked or reported something, or went quiet not long ago. */
  const canAck = (r: DeskRow) => r.state === "waiting" || r.state === "done" || !!r.recent;

  /** One conversation in the list. `who` names its person, for the lists at the top; those also carry the "done with this" button. */
  function rowHtml(r: DeskRow, who = false): string {
    const p = presenceOf(r);
    const sub = who ? [memberOf(r)?.name ?? t("deskNobody"), stateText(p) || ago(r.lastAt ?? undefined)] : [toolName(r.tool), ago(r.lastAt ?? undefined)];
    const ok = who && canAck(r) ? `<button class="dr-ok" data-ack="${esc(r.key)}" title="${esc(t("ack"))}" aria-label="${esc(t("ack"))}">✓</button>` : "";
    return `<li class="${ok ? "has-ok" : ""}"><button class="dr ${r.key === openKey ? "on" : ""}" data-key="${esc(r.key)}" title="${esc(r.title)}">
      <span class="dr-t">${p ? `<span class="dot ${p}" title="${esc(stateText(p))}"></span>` : ""}${pins.has(r.key) && !who ? `<span class="pin" title="${esc(t("deskPinned"))}">▪</span>` : ""}${esc(r.isNew ? t("deskNew") : r.title || t("deskUntitled"))}${r.here ? ` <span class="here" title="${esc(t("deskHere"))}">&gt;_</span>` : ""}</span>
      <span class="small muted">${esc(sub.filter(Boolean).join(" · "))}</span></button>${ok}</li>`;
  }

  /** A list at the top of the rail: its name, how many, and one button that says "done" for all of them. */
  function topHtml(kind: string, head: string, hint: string, list: DeskRow[], more = 0): string {
    if (!list.length) return "";
    const clear = list.some(canAck) ? `<button class="now-clear" data-ack-all="${kind}" title="${esc(t("deskClearHint"))}">✓ ${esc(t("deskClear"))}</button>` : "";
    return `<div class="now ${kind}"><div class="now-h" title="${esc(hint)}"><b>${esc(head)}</b><span class="now-n">${list.length + more}</span>${clear}</div><ul class="dg-l">${list.map((r) => rowHtml(r, true)).join("")}${
      more ? `<li class="dg-more"><button class="link" data-more="${kind}">${esc(t("deskMore", { n: more }))}</button></li>` : ""
    }</ul></div>`;
  }

  function groupHtml(id: string, head: string, own: DeskRow[], searching: boolean, tip = ""): string {
    // The unassigned group carries the sorting button: this is where the person sees what belongs to nobody.
    const pending = id === NOBODY ? d.pending() : 0;
    if (!own.length && !pending) return "";
    const open = searching || !closed.has(id);
    const all = searching || fullGroups.has(id);
    // The open conversation stays in view even when it is older than the first few.
    const cut = all ? own : own.filter((r, i) => i < PER_GROUP || r.key === openKey);
    if (open) order.push(...cut.map((r) => r.key).filter((k) => !order.includes(k)));
    const plus = id === NOBODY ? "" : `<button class="dg-new" data-new="${esc(id)}" title="${esc(t("deskNewFor", { name: d.members().find((m) => m.id === id)?.name ?? "" }))}" aria-label="${esc(t("deskNew"))}">+</button>`;
    const sort = pending ? `<button class="link dg-sort" data-sort="1">${esc(t("placeNow"))} (${pending})</button>` : "";
    return `<div class="dg"><div class="dg-top"><button class="dg-h" data-group="${esc(id)}" aria-expanded="${open}" title="${esc(tip)}">${head}<span class="small muted">${own.length || pending}</span>${open ? "" : `<span class="dg-a">▸</span>`}</button>${sort}${plus}</div>
      ${open ? `<ul class="dg-l">${cut.map((r) => rowHtml(r)).join("")}${cut.length < own.length ? `<li class="dg-more"><button class="link" data-more="${esc(id)}">${esc(t("deskMore", { n: own.length - cut.length }))}</button></li>` : ""}</ul>` : ""}</div>`;
  }

  /** The list of tools a new conversation can be started in, under the search box. */
  function renderNewMenu(): void {
    newBtn.textContent = `+ ${t("deskNew")}`;
    newBtn.title = t("deskNewHint");
    newBtn.setAttribute("aria-haspopup", "dialog");
  }

  /** The tool to suggest for a member (or anyone): the one used last for them, else the first. */
  function bestTool(who: string): string | undefined {
    const all = d.tools(who || undefined);
    const launcher = (tool: string) => STARTS_AS[tool] ?? tool;
    const used = rows.find((r) => (!who || r.memberId === who) && all.some((tl) => tl.id === launcher(r.tool)));
    return used ? launcher(used.tool) : all[0]?.id;
  }

  /** Opens the new-conversation window: for a member when given, else a clean one for nobody yet. Everything
   *  is picked in advance, so most of the time Start is the only click. */
  function openNew(id = ""): void {
    nc = { who: d.members().some((m) => m.id === id) ? id : "", tool: "", dir: "", other: "" };
    nc.tool = bestTool(nc.who) ?? "";
    renderNc();
    loadDirs(nc.who);
    const focusStart = () => ncEl.querySelector<HTMLButtonElement>("[data-nc=start]")?.focus();
    focusStart();
    if (on) return;
    // From the office the list may not have been read yet, and the suggested tool comes from it.
    const opened = nc;
    const first = nc.tool;
    void d.list().then(
      (list) => {
        rows = list;
        if (nc !== opened || nc.tool !== first) return;
        nc.tool = bestTool(nc.who) ?? "";
        renderNc();
        focusStart();
      },
      () => undefined,
    );
  }

  function loadDirs(who: string): void {
    if (!who || dirsOf.has(who) || !d.folders) return;
    dirsOf.set(who, null);
    void d.folders(who).then(
      (f) => {
        dirsOf.set(who, f);
        if (nc?.who === who) renderNc();
      },
      () => dirsOf.set(who, []),
    );
  }

  function closeNc(): void {
    nc = undefined;
    renderNc();
    if (on) newBtn.focus();
  }

  function renderNc(): void {
    ncEl.hidden = !nc;
    if (!nc) return void (ncEl.innerHTML = "");
    const c = nc;
    const tools = d.tools(c.who || undefined);
    if (!tools.some((tl) => tl.id === c.tool)) c.tool = bestTool(c.who) ?? "";
    const best = tools.length > 1 ? bestTool(c.who) : undefined;
    const dirs = c.who ? dirsOf.get(c.who) : [];
    // The folder: the one this member worked in last, picked in advance; home when there is none.
    if (!c.dir && dirs) c.dir = dirs[0]?.path ?? "~";
    const m = d.members().find((x) => x.id === c.who);
    const bound = !!m?.profile?.tool && tools.length === 1;
    const opt = (v: string, label: string, on: boolean) => `<option value="${esc(v)}" ${on ? "selected" : ""}>${esc(label)}</option>`;
    const who = [opt("", t("deskNobody"), !c.who), ...d.members().map((x) => opt(x.id, `${x.name} · ${x.role}`, x.id === c.who))].join("");
    const toolBtns = tools.length
      ? tools
          .map(
            (tl) =>
              `<button type="button" class="nc-tool ${tl.id === c.tool ? "on" : ""}" role="radio" aria-checked="${tl.id === c.tool}" data-nc-tool="${esc(tl.id)}" style="--tool:${toolColor(tl.id)}">${esc(tl.label)}${
                tl.id === best ? ` <span class="tag" title="${esc(t("deskBestHint"))}">${esc(t("deskBest"))}</span>` : ""
              }</button>`,
          )
          .join("")
      : `<p class="small muted">${esc(t("deskNewNone"))}</p>`;
    const dirOpts = dirs === null || dirs === undefined
      ? opt(c.dir, "…", true)
      : [
          ...dirs.map((f) => opt(f.path, `${f.label} — ${f.path}`, f.path === c.dir)),
          opt("~", t("ncHome"), c.dir === "~"),
          opt("other", t("ncOther"), c.dir === "other"),
        ].join("");
    ncEl.innerHTML = `<div class="nc-box" role="dialog" aria-modal="true" aria-labelledby="ncTitle">
      <h3 id="ncTitle">${esc(m ? t("deskNewFor", { name: m.name }) : t("deskNew"))}</h3>
      <label class="nc-f"><span>${esc(t("ncWho"))}</span><select data-nc="who">${who}</select></label>
      <div class="nc-f"><span>${esc(t("ncTool"))}</span><div class="nc-tools" role="radiogroup">${toolBtns}</div></div>
      ${m ? "" : `<p class="small muted nc-note">${esc(t("ncClean"))}</p>`}
      ${bound && m ? `<p class="small muted nc-note">${esc(t("ncBound", { name: m.name, tool: tools[0]!.label }))}</p>` : ""}
      <label class="nc-f"><span>${esc(t("ncDir"))}</span><select data-nc="dir">${dirOpts}</select></label>
      ${c.dir === "other" ? `<input class="nc-other" data-nc="other" spellcheck="false" autocomplete="off" placeholder="${esc(t("ncOtherPh"))}" value="${esc(c.other)}"/>` : ""}
      <p class="small muted nc-note">${esc(t("ncDirHint"))}</p>
      <div class="nc-btns"><button type="button" class="btn small secondary" data-nc="cancel">${esc(t("rulesCancel"))}</button><button type="button" class="btn small" data-nc="start" ${c.tool ? "" : "disabled"}>${esc(t("ncStart"))}</button></div>
    </div>`;
  }

  function startNc(): void {
    if (!nc || !nc.tool) return;
    const cwd = nc.dir === "other" ? nc.other.trim() : nc.dir;
    if (nc.dir === "other" && !cwd) return void ncEl.querySelector<HTMLInputElement>("[data-nc=other]")?.focus();
    const { who, tool } = nc;
    nc = undefined;
    renderNc();
    startNew(who || undefined, tool, cwd || undefined);
  }

  function startNew(memberId: string | undefined, tool: string, cwd?: string): void {
    void begin(memberId, (cols, rows) => d.newTerm(memberId, tool, cols, rows, cwd), tool);
  }

  /** Opens a new conversation's terminal here, started by `start`, and shows it. */
  function begin(memberId: string | undefined, start: (cols: number, rows: number) => Promise<{ key: string; pasted?: boolean }>, tool = ""): Promise<boolean> {
    show(true);
    const size = openKey ? terms.get(openKey)?.fit.proposeDimensions() : undefined;
    return start(size?.cols || 120, size?.rows || 32).then(
      async (r) => {
        remember(r.key, true);
        wantStart.add(r.key);
        openKey = r.key;
        addTab(r.key);
        if (memberId) closed.delete(memberId);
        if (r.pasted) d.toast(t("startedPaste", { tool: d.tools(memberId).find((x) => x.id === tool)?.label ?? tool }));
        render();
        await refresh();
        return true;
      },
      (e) => {
        d.toast(d.explain(e));
        return false;
      },
    );
  }

  function renderList(): void {
    renderNewMenu();
    search.placeholder = t("deskSearch");
    const q = fold(query.trim());
    // One button per AI tool that has conversations, most used first. Picking one lists only its conversations under everyone.
    const count = new Map<string, number>();
    for (const r of rows) count.set(r.tool, (count.get(r.tool) ?? 0) + 1);
    if (onlyTool && !count.has(onlyTool)) onlyTool = undefined;
    const pick = (tool: string | undefined, label: string, n: number) => `<option value="${esc(tool ?? "")}">${esc(label)} · ${n}</option>`;
    const tools = count.size > 1 ? [pick(undefined, t("deskAllTools"), rows.length), ...[...count].sort((a, b) => b[1] - a[1]).map(([tool, n]) => pick(tool, toolName(tool), n))].join("") : "";
    if (tools !== lastTools) {
      lastTools = tools;
      toolsEl.innerHTML = tools;
      toolsEl.hidden = !tools;
    }
    toolsEl.value = onlyTool ?? "";
    toolsEl.title = t("deskToolHint");
    toolsEl.classList.toggle("on", !!onlyTool);
    toolsEl.style.setProperty("--tool", onlyTool ? colorOf(onlyTool) : "transparent");
    const shown = rows.filter((r) => (!onlyTool || r.tool === onlyTool) && (!q || matches(r, q)));
    const by = new Map<string, DeskRow[]>();
    for (const r of shown) {
      const id = r.memberId && memberOf(r) ? r.memberId : NOBODY;
      by.set(id, [...(by.get(id) ?? []), r]);
    }
    // People who are at work come first, then whoever talked last. Rows already come newest first.
    // The crew's manager stays on top: it is where work is handed out.
    const rank = (m: MemberView) => ((m as unknown as { lead?: boolean }).lead ? -1 : m.activity.presence === "off" ? 1 : 0);
    const people = d.members().filter((m) => by.has(m.id)).sort((a, b) => rank(a) - rank(b) || (by.get(b.id)![0]!.lastAt ?? "").localeCompare(by.get(a.id)![0]!.lastAt ?? ""));
    order = [];
    // What is going on right now, across everyone: who needs an answer, who is at work, who just finished.
    const now = shown.filter((r) => presenceOf(r)).sort((a, b) => STATE_ORDER[a.state!]! - STATE_ORDER[b.state!]!);
    // What went quiet not long ago and was not looked at since: it waits here before it is only one of its person's conversations.
    const recent = shown.filter((r) => r.recent && !presenceOf(r));
    const recentCut = q || fullGroups.has("recent") ? recent : recent.filter((r, i) => i < PER_RECENT || r.key === openKey);
    // Pinned conversations stay at hand; one that is at work already shows above.
    const pinned = shown.filter((r) => pins.has(r.key) && !presenceOf(r) && !recentCut.includes(r));
    order.push(...now.map((r) => r.key), ...recentCut.map((r) => r.key), ...pinned.map((r) => r.key));
    const pinHtml = pinned.length
      ? `<div class="now pinned"><div class="now-h" title="${esc(t("deskPinnedHint"))}"><b>${esc(t("deskPinned"))}</b><span class="now-n">${pinned.length}</span></div><ul class="dg-l">${pinned.map((r) => rowHtml(r, true)).join("")}</ul></div>`
      : "";
    const nowHtml = topHtml("live", t("deskNow"), t("deskNowHint"), now) + topHtml("recent", t("deskRecent"), t("deskRecentHint"), recentCut, recent.length - recentCut.length) + pinHtml;
    const parts = people.map((m) =>
      groupHtml(
        m.id,
        `<img alt="" data-portrait="${esc(m.id)}" data-agent="${m.profile ? 1 : 0}"/><span class="who"><b>${esc(m.name)}</b></span>${m.activity.presence === "off" ? "" : `<span class="dot ${m.activity.presence}"></span>`}`,
        by.get(m.id)!,
        !!q,
        m.role,
      ),
    );
    parts.push(groupHtml(NOBODY, `<span class="who"><b>${esc(t("deskNobody"))}</b></span>`, by.get(NOBODY) ?? [], !!q));
    const html = nowHtml + parts.join("") || `<p class="small muted desk-none">${esc(!listed ? t("deskReading") : q ? t("deskNoMatch") : t("deskNone"))}</p>`;
    if (html === last.list) return;
    last.list = html;
    const scroll = listEl.scrollTop;
    listEl.innerHTML = html;
    listEl.scrollTop = scroll;
    paint(listEl);
  }

  // ---------- the open conversation ----------

  function headHtml(r: DeskRow | undefined): string {
    if (!openKey) return "";
    if (!r) return `<h2>${esc(t("deskUntitled"))}</h2>`;
    const m = memberOf(r);
    // Who, where and when stay in view; the numbers someone new to AI does not need are one hover away.
    const facts = [
      ...r.models.slice(0, 2),
      typeof r.tokens === "number" ? t("deskTokens", { n: compact(r.tokens) }) : "",
      r.isNew ? "" : t("deskMessages", { n: r.userMessages }),
    ].filter(Boolean);
    const bits = [
      m ? `<button class="link strong desk-who" data-act="person" data-id="${esc(m.id)}" title="${esc(t("deskPerson", { name: m.name }))}"><img alt="" data-portrait="${esc(m.id)}" data-agent="${m.profile ? 1 : 0}"/>${esc(m.name)}</button>` : `<span class="muted">${esc(t("deskNobody"))}</span>`,
      `<span class="tag tool" style="--tool:${colorOf(r.tool)}">${esc(where(r.tool, r.origin ?? undefined))}</span>`,
      r.folder ? `<span class="tag" title="${esc(t("deskFolderHint"))}">${esc(r.folder)}</span>` : "",
      r.lastAt || facts.length ? `<span class="muted desk-facts" title="${esc(facts.join(" · "))}">${esc(r.lastAt ? ago(r.lastAt) : "")}${facts.length ? " ⓘ" : ""}</span>` : "",
    ];
    const term = showsTerm(r.key) && !blocked(r);
    const files = filesOf(r.key);
    // All the actions are the same quiet size; the yellow is kept for the view that is on.
    const acts = [
      !blocked(r) && d.popout ? `<button class="hbtn" data-act="popout" title="${esc(t("deskPopoutHint"))}"><span aria-hidden="true">⧉</span> ${esc(t("deskWindow"))}</button>` : "",
      files.length ? `<button class="hbtn" data-act="files" aria-haspopup="true" aria-expanded="${filesFor === r.key}" title="${esc(t("deskFilesHint"))}">${esc(t("deskFiles", { n: files.length }))}</button>` : "",
      // An answer that asked or reported something can be marked as seen, here as in the office.
      canAck(r) ? `<button class="hbtn ack" data-act="ack" title="${esc(t("deskAckHint"))}"><span aria-hidden="true">✓</span> ${esc(t("deskAck"))}</button>` : "",
      r.isNew ? "" : `<button class="hbtn dots" data-act="menu" aria-haspopup="menu" aria-expanded="${menuFor === r.key}" title="${esc(t("deskMoreHint"))}" aria-label="${esc(t("deskMoreHint"))}">⋯</button>`,
    ];
    const tab = (mode: string, label: string, on: boolean) => `<button class="tab ${on ? "on" : ""}" data-act="mode" data-mode="${mode}" ${r.isNew && mode === "chat" ? "disabled" : ""}>${esc(label)}</button>`;
    // A conversation open in another window has one view here, so there is nothing to switch.
    const views = blocked(r) ? "" : `<span class="views" title="${esc(t("deskModeHint"))}">${tab("chat", t("deskChat"), !term)}${tab("term", t("deskTerminal"), term)}</span>`;
    // The menus float over the conversation under the actions, so opening one moves nothing.
    const pop = menuFor === r.key ? menuHtml(r) : moveFor === r.key ? moveChooserHtml(r) : filesFor === r.key ? filesHtml(files) : "";
    const title =
      renaming === r.key
        ? `<form class="desk-rename" data-form="rename"><input id="deskRename" maxlength="60" value="${esc(renameText)}" placeholder="${esc(t("deskRenameHint"))}" aria-label="${esc(t("deskRename"))}"/><button type="submit" class="hbtn">${esc(t("save"))}</button><button type="button" class="hbtn" data-act="rename-cancel">${esc(t("rulesCancel"))}</button></form>`
        : `<h2 title="${esc(r.title)}">${esc(r.isNew ? t("deskNew") : r.title || t("deskUntitled"))}</h2>`;
    return `<div class="desk-title">${title}${views}</div>
      <div class="desk-meta"><span class="desk-bits">${bits.filter(Boolean).join("")}</span><span class="desk-acts">${acts.join("")}${pop}</span></div>${limitHtml(m, r)}`;
  }

  /** What else can be done with the conversation. Taking it out of Crewroom comes last, apart. */
  function menuHtml(r: DeskRow): string {
    const here = !!terms.get(r.key)?.alive;
    const item = (act: string, label: string, hint = "", cls = "") => `<button class="pick ${cls}" role="menuitem" data-act="${act}" title="${esc(hint)}">${esc(label)}</button>`;
    return `<div class="chooser desk-menu" role="menu">${[
      // Carrying on outside Crewroom, in a terminal of the system's own. One running here is closed first.
      !blocked(r) && !r.key.startsWith("new:") ? item("outside", t(WINDOWS ? "deskOutsideWin" : "deskOutside"), t("deskOutsideHint", { tool: toolName(r.tool) })) : "",
      d.rename ? item("rename", t("deskRename"), t("deskRenameHint")) : "",
      item("pin", pins.has(r.key) ? t("deskUnpin") : t("deskPin"), t("deskPinnedHint")),
      item("move", t("deskMoveTo"), t("whose")),
      here ? item("stop", t("deskStop"), t("deskStopHint")) : "",
      `<hr/>`,
      item("remove", t("delete"), t("deleteHint"), "danger"),
    ].join("")}</div>`;
  }

  /** Files the tool touched in the part of the conversation that was read, the latest first. */
  function filesOf(key: string): string[] {
    const talk = talks.get(key);
    if (!talk) return [];
    const seen: string[] = [];
    for (let i = talk.turns.length - 1; i >= 0; i--) {
      for (const s of [...(talk.turns[i]!.steps ?? [])].reverse()) if (s.path && !seen.includes(s.path)) seen.push(s.path);
    }
    return seen;
  }

  function filesHtml(files: string[]): string {
    const talk = openKey ? talks.get(openKey) : undefined;
    return `<div class="desk-files"><div class="small muted">${esc(t(talk && talk.from > 0 ? "deskFilesPart" : "deskFilesAll"))}</div><ul>${files
      .slice(0, 80)
      .map((p) => `<li><button class="link" data-act="reveal" data-path="${esc(p)}" title="${esc(`${t("deskReveal")}: ${p}`)}">${esc(baseName(p))}</button> <span class="small muted">${esc(p.slice(0, Math.max(0, p.length - baseName(p).length - 1)))}</span></li>`)
      .join("")}</ul></div>`;
  }

  /** The member's AI ran out of its usage, as in the office: carry on in another tool from here. */
  function limitHtml(m: MemberView | undefined, r: DeskRow): string {
    const lim = (m as (MemberView & { limit?: { tool: string; resetsAt?: string; text?: string } }) | undefined)?.limit;
    if (!m || !lim || lim.tool !== r.tool) return "";
    const at = lim.resetsAt ? new Date(lim.resetsAt) : undefined;
    const when = at && !Number.isNaN(at.getTime()) ? t("limitResets", { t: at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) }) : lim.text ?? "";
    const bound = !!m.profile?.tool;
    return `<div class="card alert desk-limit"><b>${esc(t("limitTitle", { name: m.name, tool: toolName(lim.tool) }))}</b>${when ? `<div class="small">${esc(when)}</div>` : ""}${
      bound ? `<div class="small muted">${esc(t("limitBound", { name: m.name, tool: toolName(r.tool) }))}</div>` : d.handoff ? `<div class="row"><button class="btn small" data-act="handoff" data-id="${esc(m.id)}">${esc(t("limitAction"))}</button></div>` : ""
    }</div>`;
  }

  /** The conversations open as tabs, above the one that is shown. */
  function tabsHtml(): string {
    if (tabs.length < 2) return "";
    return tabs
      .map((k, i) => {
        const r = rowOf(k);
        const title = r ? (r.isNew ? t("deskNew") : r.title || t("deskUntitled")) : t("deskUntitled");
        const p = r ? presenceOf(r) : undefined;
        return `<span class="dtab ${k === openKey ? "on" : ""}"><button role="tab" aria-selected="${k === openKey}" data-tab="${esc(k)}" title="${esc(`${title}${i < 9 ? ` (Ctrl+${i + 1})` : ""}`)}">${p ? `<span class="dot ${p}"></span>` : ""}<span class="dtab-t">${esc(title)}</span>${runsHere(k) ? ` <span class="here">&gt;_</span>` : ""}</button><button class="dtab-x" data-untab="${esc(k)}" title="${esc(t("deskTabClose"))}" aria-label="${esc(t("deskTabClose"))}">×</button></span>`;
      })
      .join("");
  }

  function renderTabs(): void {
    const html = tabsHtml();
    if (html === last.tabs) return;
    last.tabs = html;
    tabsEl.innerHTML = html;
    tabsEl.hidden = !html;
    tabsEl.querySelector(".dtab.on")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  function addTab(key: string): void {
    if (tabs.includes(key)) return;
    tabs.push(key);
    // The oldest tab whose tool is not running here makes room.
    while (tabs.length > MAX_TABS) {
      const drop = tabs.find((k) => k !== key && !runsHere(k)) ?? tabs[0]!;
      tabs = tabs.filter((k) => k !== drop);
    }
    saveList(TABS, tabs);
  }

  /** Closes a tab. Its conversation stays in the list, and its tool keeps running if it runs here. */
  function closeTab(key: string): void {
    const i = tabs.indexOf(key);
    if (i < 0) return;
    tabs = tabs.filter((k) => k !== key);
    saveList(TABS, tabs);
    if (key === openKey) {
      const next = tabs[Math.min(i, tabs.length - 1)];
      if (next) return select(next);
      openKey = undefined;
    }
    render();
  }

  function togglePin(key: string): void {
    if (pins.has(key)) pins.delete(key);
    else pins.add(key);
    saveList(PINS, pins);
    render();
  }

  // ---------- a question on the tool's screen ----------

  /** The question the conversation's tool waits on, when its terminal runs here and its screen shows one. */
  function choiceOf(key: string): Choice | undefined {
    const tm = terms.get(key);
    if (!tm?.alive || !tm.lastOut || Date.now() - tm.lastOut < ASK_QUIET_MS) return undefined;
    if ((answeredAt.get(key) ?? 0) >= tm.lastOut) return undefined;
    const b = tm.x.buffer.active;
    const screen: string[] = [];
    for (let y = Math.max(0, b.baseY + tm.x.rows - 40); y < b.baseY + tm.x.rows; y++) screen.push(b.getLine(y)?.translateToString(true) ?? "");
    return choiceOnScreen(screen);
  }

  function choiceHtml(c: Choice, name: string): string {
    return `<div class="turn assistant asks"><span class="who">${esc(t("deskAsks", { tool: name }))}</span>${c.lines.length ? `<div class="ask-q">${c.lines.map((l) => `<div>${esc(l)}</div>`).join("")}</div>` : ""}<div class="ask-opts">${c.options
      .map((o, i) => `<button class="btn small ${i === c.marked ? "" : "secondary"}" data-act="choose" data-n="${i}">${esc(o)}</button>`)
      .join("")}</div><button class="link small" data-act="mode" data-mode="term">${esc(t("deskAsksTerm"))}</button></div>`;
  }

  /** Carries the conversation on in a terminal outside Crewroom. When its tool runs here, that one is
   *  closed first, so the conversation is never open twice; the outside one picks up where it stopped. */
  async function outside(key: string): Promise<void> {
    const tm = terms.get(key);
    const wasHere = !!tm?.alive;
    if (wasHere) {
      wantStart.delete(key);
      await d.term.close(key).catch(() => undefined);
      for (let i = 0; i < 40 && terms.get(key)?.alive; i++) await sleep(100);
      await sleep(300);
    }
    d.resume(key);
    if (wasHere) setTimeout(() => d.toast(t("deskOutsideMoved")), 2500);
  }

  /** Picks an answer the way a person would at the keyboard: arrow keys to it, then Enter. */
  async function choose(key: string, n: number): Promise<void> {
    const c = choiceOf(key);
    const tm = terms.get(key);
    if (!c || !tm || n < 0 || n >= c.options.length) return;
    answeredAt.set(key, tm.lastOut);
    renderMain();
    const step = n > c.marked ? "\x1b[B" : "\x1b[A";
    try {
      for (let i = 0; i < Math.abs(n - c.marked); i++) {
        await d.term.write(tm.key, step);
        await sleep(60);
      }
      await d.term.write(tm.key, "\r");
    } catch (e) {
      d.toast(d.explain(e));
    }
  }

  /** Who this conversation can be handed to, under its title: the same choice the office used to keep. */
  function moveChooserHtml(r: DeskRow): string {
    const opts = d.moveOptions(r.key, r.memberId ?? undefined)
      .map((m) => `<button class="pick" data-act="move-to" data-to="${esc(m.id)}">${esc(m.name)} <span class="muted">${esc(m.role)}</span></button>`)
      .join("");
    return `<div class="chooser desk-move">${opts}
      <button class="pick strong" data-act="move-to" data-to="new">${esc(t("newPerson"))}</button>
      <button class="pick" data-act="move-to" data-to="none">${esc(t("nobody"))}</button></div>`;
  }

  /** What the tool did on the way to an answer: one line that opens into the list of steps. */
  function stepsHtml(steps: DeskStep[], id: string): string {
    const count = new Map<string, number>();
    for (const s of steps) count.set(s.name, (count.get(s.name) ?? 0) + 1);
    const names = [...count].map(([n, c]) => (c > 1 ? `${n} ×${c}` : n)).join(", ");
    const open = openSteps.has(id);
    const list = open
      ? `<div class="steps-l">${steps.slice(0, MAX_STEPS).map((s) => `<div class="step"><b>${esc(s.name)}</b> <span>${esc(s.what ?? "")}</span>${
          s.path ? ` <button class="link" data-act="reveal" data-path="${esc(s.path)}" title="${esc(s.path)}">${esc(t("deskReveal"))}</button>` : ""
        }</div>`).join("")}${steps.length > MAX_STEPS ? `<div class="step muted">+${steps.length - MAX_STEPS}</div>` : ""}</div>`
      : "";
    return `<button class="steps-h" data-act="steps" data-turn="${esc(id)}" aria-expanded="${open}">${open ? "▾" : "▸"} ${esc(t("deskSteps", { n: steps.length }))} <span class="muted">${esc(names)}</span></button>${list}`;
  }

  /** A picture from the conversation. One on this computer is fetched once, then shown; a click goes to where it is. */
  /** A picture's small copy, fetched once; the ones not shown for longest are let go beyond a few dozen. */
  function picture(path: string): string | null | undefined {
    const known = pics.get(path);
    if (known !== undefined) {
      // Still in use: it moves to the newest end.
      pics.delete(path);
      pics.set(path, known);
      return known;
    }
    pics.set(path, null);
    void d.picture(path).then((src) => {
      if (!src || !pics.has(path)) return;
      pics.set(path, src);
      renderMain();
    }).catch(() => undefined);
    for (const k of pics.keys()) {
      if (pics.size <= MAX_PICS) break;
      pics.delete(k);
    }
    return undefined;
  }

  /** Pictures still to come below the one being drawn, while a conversation is drawn. */
  let picsBelow = 0;
  /** Earlier pictures the person asked to see. */
  const wantedPics = new Set<string>();

  function pictureHtml(p: DeskPicture, id: string, i: number): string {
    const pid = `${id}/${i}`;
    const recent = --picsBelow < SHOWN_PICS;
    if (!recent && !wantedPics.has(pid) && (p.path || p.data)) {
      return `<button class="btn small secondary" data-act="showpic" data-pic="${esc(pid)}">${esc(t("deskShowPicture"))}${p.path && !p.inline ? ` · ${esc(baseName(p.path))}` : ""}</button>`;
    }
    const zoom = (src: string) => `<button class="pic ${zoomed.has(pid) ? "big" : ""}" data-act="zoom" data-pic="${esc(pid)}"><img alt="" loading="lazy" decoding="async" src="${esc(src)}"/></button>`;
    if (p.path) {
      const src = picture(p.path);
      if (!src) return "";
      return p.inline ? zoom(src) : `<button class="pic" data-act="reveal" data-path="${esc(p.path)}" title="${esc(`${t("deskReveal")}: ${p.path}`)}"><img alt="" loading="lazy" decoding="async" src="${esc(src)}"/><span class="small">${esc(baseName(p.path))}</span></button>`;
    }
    return p.data ? zoom(p.data) : "";
  }

  function turnHtml(tn: DeskTurn, index: number, name: string): string {
    const person = tn.role === "person";
    const id = `${openKey}#${index}`;
    const long = tn.text.length > LONG_TURN;
    const clip = long && !unfolded.has(id);
    const text = !tn.text ? "" : person ? `<div class="turn-t">${esc(tn.text)}</div>` : answerHtml(tn.text);
    const pictures = (tn.pictures ?? []).map((p, i) => pictureHtml(p, id, i)).join("");
    return `<div class="turn ${person ? "person" : "assistant"} ${clip ? "clip" : ""}"><span class="who">${esc(person ? t("deskYou") : name)}</span>${
      tn.steps?.length ? stepsHtml(tn.steps, id) : ""
    }<div class="turn-b">${text}</div>${pictures ? `<div class="pics">${pictures}</div>` : ""}${
      long ? `<button class="link" data-act="unfold" data-turn="${esc(id)}">${esc(clip ? t("deskUnfold") : t("deskFold"))}</button>` : ""
    }</div>`;
  }

  function bodyHtml(r: DeskRow | undefined): string {
    if (!openKey) return `<div class="desk-empty"><div class="desk-prompt">&gt;_</div>${esc(listed && !rows.length ? t("deskNone") : t("deskEmpty"))}<div class="small">${esc(t("deskKeys"))}</div></div>`;
    const err = errors.get(openKey);
    if (err) return `<div class="card error small">${esc(err)}</div>`;
    const talk = talks.get(openKey);
    if (!talk) return `<div class="desk-empty">${esc(t("deskReading"))}</div>`;
    if (!talk.turns.length && !unseen.has(openKey)) return `<div class="desk-empty">${esc(t("deskNoText"))}</div>`;
    const name = toolName(r?.tool ?? openKey.split(":")[0]);
    const sent = unseen.get(openKey);
    if (sent && arrived(sent, talk)) unseen.delete(openKey);
    const waiting = unseen.get(openKey);
    // A question the tool asks on its screen (may it run this, edit that) is answered here too, not only in the terminal.
    const asks = choiceOf(openKey);
    picsBelow = talk.turns.reduce((n, tn) => n + (tn.pictures?.length ?? 0), 0);
    return `${talk.from > 0 ? `<button class="btn small secondary desk-earlier" data-act="earlier">${esc(t("deskEarlier", { n: talk.from }))}</button>` : ""}${talk.turns.map((tn, i) => turnHtml(tn, talk.from + i, name)).join("")}${
      waiting ? `<div class="turn person unseen"><span class="who">${esc(t("deskYou"))}</span><div class="turn-t">${esc(waiting.text)}</div><span class="small muted">${esc(terms.get(openKey)?.alive ? t("deskSending") : t("deskStarting", { tool: name }))}</span></div>` : ""
    }${asks ? choiceHtml(asks, name) : r?.state === "working" ? `<div class="turn assistant busy"><span class="who">${esc(name)}</span><span class="dots">${esc(t("working"))}<i>.</i><i>.</i><i>.</i></span></div>` : ""}`;
  }

  function poppedHtml(): string {
    return `<div class="desk-empty"><div class="desk-prompt">⧉</div>${esc(t("deskPopped"))}<div class="row"><button class="btn small" data-act="popout">${esc(t("deskPopShow"))}</button><button class="btn small secondary" data-act="popin">${esc(t("deskPopBack"))}</button></div></div>`;
  }

  /** Whether the history now holds the message that was sent: a message of the person's with that
   *  text, or any message of theirs written after it was typed into the tool. Other new messages
   *  (a brief the tool was started with, its answer to that) do not count. */
  function arrived(u: Unseen, talk: DeskTalk): boolean {
    if (talk.total <= u.total) return false;
    const squash = (s: string) => s.replace(/\s+/g, " ").trim();
    const want = squash(u.text).slice(0, 60);
    return talk.turns.some((tn, i) => {
      const at = talk.from + i;
      if (at < u.total || tn.role !== "person") return false;
      return squash(tn.text).includes(want) || (u.typedTotal !== undefined && at >= u.typedTotal);
    });
  }

  /** Open in another window. It cannot be written to from here as well: two writers would mix the conversation up. */
  function blocked(r: DeskRow | undefined): boolean {
    return !!r && !!r.live && !r.here && !terms.get(r.key)?.alive;
  }

  function footHtml(r: DeskRow | undefined): string {
    if (!openKey || !r) return "";
    const tool = toolName(r.tool);
    if (blocked(r)) {
      return `<span class="small grow">${esc(t("deskElsewhere"))}</span>
        <button class="btn small" data-act="resume">${esc(t("deskGoThere"))}</button>`;
    }
    const here = !!terms.get(r.key)?.alive;
    if (showsTerm(r.key)) {
      return `<span class="small muted grow">${esc(t("deskTermHint", { tool }))}</span>`;
    }
    // One way on: write and send. Sending carries the conversation on here; the terminal is the switch at
    // the top, and a window of its own is in the "more" menu.
    return `<textarea id="deskInput" rows="2" spellcheck="false" placeholder="${esc(t("deskWrite", { tool }))}"></textarea>
      <span class="col">${here ? `<span class="small"><span class="dot working"></span>${esc(t("deskHere"))}</span>` : ""}
      <button class="btn" data-act="send" title="${esc(here ? "" : t("deskSendHint", { tool }))}">${esc(t("deskSend"))}</button></span>`;
  }

  function renderMain(): void {
    const r = rowOf(openKey);
    const head = headHtml(r);
    if (head !== last.head) {
      last.head = head;
      headEl.innerHTML = head;
      headEl.hidden = !head;
      paint(headEl);
      // Drawn again while being typed into: the typing goes on where it was.
      const inp = renaming ? headEl.querySelector<HTMLInputElement>("#deskRename") : null;
      if (inp) {
        inp.focus();
        inp.setSelectionRange(inp.value.length, inp.value.length);
      }
    }
    const foot = footHtml(r);
    if (foot !== last.foot) {
      last.foot = foot;
      // What was being typed survives the bar being drawn again.
      const typing = document.activeElement?.id === "deskInput";
      footEl.innerHTML = foot;
      footEl.hidden = !foot;
      const input = document.getElementById("deskInput") as HTMLTextAreaElement | null;
      if (input) {
        input.value = drafts.get(openKey ?? "") ?? "";
        if (typing) input.focus();
      }
    }
    renderTabs();
    const term = !!openKey && showsTerm(openKey) && !blocked(r);
    // A terminal in a window of its own is drawn there only: two screens of different sizes on one tool would fight.
    const away = term && popped.has(openKey!);
    bodyEl.hidden = term && !away;
    termEl.hidden = !term || away;
    if (term && !away) showTerm(openKey!);
    // The chat is not drawn behind a terminal: it is read again when it is shown.
    if (!term && openKey) shownAt.set(openKey, Date.now());
    // A conversation let go while it was not shown is read again now.
    if (!term && openKey && !talks.has(openKey) && !reading.has(openKey) && !errors.has(openKey)) void load(openKey);
    const body = away ? poppedHtml() : term ? "" : bodyHtml(r);
    if (body !== last.body) {
      last.body = body;
      // New messages scroll into view only for someone already reading the end.
      const atEnd = bodyEl.scrollHeight - bodyEl.scrollTop - bodyEl.clientHeight < 60;
      const scroll = bodyEl.scrollTop;
      bodyEl.innerHTML = body;
      const kept = anchor?.key === openKey ? anchor : undefined;
      if (kept && talks.get(openKey!)?.turns.length) {
        // Earlier messages came in above: the place being read stays where it was.
        bodyEl.scrollTop = kept.top + (bodyEl.scrollHeight - kept.height);
        anchor = undefined;
      } else bodyEl.scrollTop = jump || atEnd ? bodyEl.scrollHeight : scroll;
      if (openKey && talks.has(openKey)) jump = false;
    }
  }

  function render(): void {
    renderList();
    renderMain();
  }

  // ---------- terminals ----------

  function makeTerm(key: string): Tm {
    const x = new Terminal({
      fontFamily: '"Cascadia Mono", Consolas, ui-monospace, monospace',
      fontSize: 13,
      cursorBlink: true,
      scrollback: 5000,
      theme: { background: "#17141b", foreground: "#efe6d4", cursor: "#ffcc33", cursorAccent: "#17141b", selectionBackground: "#5a4f66" },
    });
    const fit = new FitAddon();
    x.loadAddon(fit);
    wireLinks(x, (url) => d.openLink?.(url));
    const el = document.createElement("div");
    el.className = "term-host";
    const tm: Tm = { key, x, fit, el, mounted: false, alive: false, seen: 0, queue: [], lastOut: 0 };
    // Keys go to the tool as typed. The terminal also answers the tool's questions about the screen this way.
    x.onData((data) => void d.term.write(tm.key, data).catch(() => undefined));
    x.onResize(({ cols, rows }) => void d.term.resize(tm.key, cols, rows).catch(() => undefined));
    x.attachCustomKeyEventHandler((e) => {
      if (e.type !== "keydown") return true;
      // The desk's own keys are not typed into the tool.
      if (e.ctrlKey && (e.code === "Backquote" || e.code === "Period" || /^Digit[1-9]$/.test(e.code))) return false;
      if (e.ctrlKey && e.shiftKey && e.code === "KeyO") return false;
      if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) return false;
      if (e.ctrlKey && e.shiftKey && e.code === "KeyC") {
        const picked = x.getSelection();
        if (picked) void navigator.clipboard.writeText(picked).catch(() => undefined);
        return false;
      }
      // Ctrl+V is left to the page, whose paste the terminal then types in.
      if (e.ctrlKey && !e.shiftKey && !e.altKey && e.code === "KeyV") return false;
      return true;
    });
    terms.set(key, tm);
    return tm;
  }

  function draw(tm: Tm, e: TermData): void {
    if (e.end <= tm.seen) return;
    tm.seen = e.end;
    tm.lastOut = Date.now();
    tm.x.write(e.data);
    // Once the screen is still, the chat looks whether the tool is asking something.
    if (on && tm.key === openKey && !showsTerm(tm.key)) {
      clearTimeout(askTimer);
      askTimer = window.setTimeout(renderMain, ASK_QUIET_MS + 50);
    }
  }

  /** Makes sure the conversation's tool runs in a terminal here. Resolves true when it was started just now. */
  function join(key: string): Promise<boolean> {
    const tm = terms.get(key) ?? makeTerm(key);
    if (tm.alive) return Promise.resolve(false);
    tm.joining ??= (async () => {
      try {
        const size = tm.mounted ? tm.fit.proposeDimensions() : undefined;
        const r = await d.term.open(key, size?.cols || 120, size?.rows || 32);
        if (r.fresh) tm.x.reset();
        if (r.id !== undefined && gone.has(r.id)) throw new Error("term-closed");
        tm.id = r.id;
        tm.endedAt = undefined;
        tm.seen = 0;
        draw(tm, { key, data: r.replay, end: r.end });
        tm.seen = r.end;
        tm.alive = true;
        for (const e of tm.queue.splice(0)) if (e.id === undefined || e.id === tm.id) draw(tm, e);
        if (tm.mounted) tm.fit.fit();
        // What the chat says about the tool ("starting here") follows at once.
        if (tm.key === openKey) setTimeout(renderMain);
        return r.fresh;
      } finally {
        tm.queue = [];
        tm.joining = undefined;
      }
    })();
    return tm.joining;
  }

  /** Puts the conversation's terminal on screen, starting its tool when it is not running here yet. */
  function showTerm(key: string): void {
    const tm = terms.get(key) ?? makeTerm(key);
    for (const [k, other] of terms) other.el.hidden = k !== key;
    if (!tm.mounted) {
      termEl.appendChild(tm.el);
      tm.x.open(tm.el);
      tm.mounted = true;
    }
    tm.fit.fit();
    if (!document.activeElement?.closest("#deskRail")) tm.x.focus();
    if (tm.alive || tm.joining) return;
    void join(key).then(
      () => renderMain(),
      (e) => {
        wantStart.delete(key);
        // A tool that cannot be carried on from a terminal is opened the way it can be: its own app.
        if (/zcode-only|cannot-resume/.test(e instanceof Error ? e.message : String(e))) d.resume(key);
        else d.toast(d.explain(e));
        renderMain();
      },
    );
  }

  d.term.onData((e) => {
    const tm = terms.get(e.key);
    if (!tm) return;
    if (tm.alive) {
      // Late output of an earlier terminal of this conversation is not this one's.
      if (e.id === undefined || tm.id === undefined || e.id === tm.id) draw(tm, e);
    } else if (tm.joining) tm.queue.push(e);
  });

  // A new conversation's terminal is listed under a stand-in key until its tool has written the
  // conversation; everything the window keeps by key then follows it to the real one.
  d.term.onMoved(({ from, to }) => {
    const tm = terms.get(from);
    if (tm) {
      terms.delete(from);
      tm.key = to;
      terms.set(to, tm);
    }
    if (wantStart.delete(from)) wantStart.add(to);
    // The view it was left in goes with it to its real key.
    const mode = modeOf.get(from);
    if (mode !== undefined) {
      modeOf.delete(from);
      remember(to, mode);
    }
    for (const map of [modeOf, drafts] as Map<string, unknown>[]) {
      if (!map.has(from)) continue;
      map.set(to, map.get(from));
      map.delete(from);
    }
    if (openKey === from) openKey = to;
    if (tabs.includes(from)) saveList(TABS, (tabs = tabs.map((k) => (k === from ? to : k))));
    if (pins.delete(from)) {
      pins.add(to);
      saveList(PINS, pins);
    }
    render();
    void refresh();
  });

  d.term.onExit(({ key, id }) => {
    const tm = terms.get(key);
    if (!tm) return;
    // The goodbye of an earlier terminal of this conversation: the one running now is another.
    if (id !== undefined && tm.id !== undefined && id !== tm.id) return;
    if (id !== undefined) gone.add(id);
    // Still joining: whether that goodbye was this terminal's is known once the app has said which one it is.
    if (tm.joining && !tm.alive) return;
    tm.alive = false;
    tm.endedAt = Date.now();
    wantStart.delete(key);
    tm.x.write(`\r\n\x1b[2m[${t("deskEnded")}]\x1b[0m\r\n`);
    if (key === openKey) renderMain();
    void refresh();
  });

  new ResizeObserver(() => {
    const tm = openKey ? terms.get(openKey) : undefined;
    if (on && tm?.mounted && !termEl.hidden) tm.fit.fit();
  }).observe(termEl);

  /** Waits until a tool that was just started takes input. A tool says so itself when it turns on
   *  pasting for its input box (every terminal is told that); one that never does is taken to be
   *  ready once it has printed something and then stayed quiet for a while. */
  async function settled(tm: Tm): Promise<void> {
    const from = Date.now();
    let boxAt = 0;
    while (Date.now() - from < START_MS) {
      await sleep(250);
      if (!tm.alive) throw new Error("term-closed");
      const now = Date.now();
      if (tm.x.modes.bracketedPasteMode) {
        boxAt ||= now;
        if (now - boxAt >= READY_MS) return;
      } else {
        boxAt = 0;
        if (tm.lastOut && now - tm.lastOut > QUIET_MS) return;
      }
    }
  }

  /** Types the message into the conversation's tool, starting it here first when needed. */
  async function send(key: string): Promise<void> {
    const text = (drafts.get(key) ?? "").trim();
    if (!text || unseen.has(key)) return;
    drafts.set(key, "");
    const input = document.getElementById("deskInput") as HTMLTextAreaElement | null;
    if (input && key === openKey) input.value = "";
    unseen.set(key, { text, total: talks.get(key)?.total ?? 0, at: Date.now() });
    // A message written in the chat is answered in the chat: the view stays, though the tool now runs here.
    if (!modeOf.has(key)) remember(key, false);
    jump = true;
    renderMain();
    try {
      const fresh = await join(key);
      const tm = terms.get(key)!;
      if (fresh) await settled(tm);
      renderMain();
      // Pasted as one piece, so line breaks stay inside the message; Enter then sends it. A tool that
      // does not take pastes gets the text as typed, on one line.
      await d.term.write(tm.key, tm.x.modes.bracketedPasteMode ? `\x1b[200~${text.replace(/\r?\n/g, "\r")}\x1b[201~` : text.replace(/\s*\r?\n\s*/g, " "));
      const u = unseen.get(key);
      if (u) u.typedTotal = talks.get(key)?.total ?? u.total;
      await sleep(250);
      await d.term.write(tm.key, "\r");
    } catch (e) {
      unseen.delete(key);
      drafts.set(key, text);
      d.toast(d.explain(e));
      last.foot = "";
      renderMain();
    }
  }

  function setMode(key: string, term: boolean): void {
    // A conversation that has no history yet can only be seen as its terminal.
    if (!term && rowOf(key)?.isNew) return;
    remember(key, term);
    // The view chosen last is the one other conversations open in.
    preferTerm = term;
    try {
      localStorage.setItem(PREF, term ? "term" : "chat");
    } catch {
      /* the choice then lasts until Crewroom closes */
    }
    // Asking for the terminal by hand also starts the tool in it.
    if (term) wantStart.add(key);
    jump = !term;
    renderMain();
    if (!term) (document.getElementById("deskInput") as HTMLTextAreaElement | null)?.focus();
  }

  // While a conversation's tool runs here, its chat is read again every little while: the answer is
  // being written right now, and waiting for the next scan of every tool would feel slow.
  setInterval(() => {
    for (const [key, u] of unseen) {
      if (Date.now() - u.at < UNSEEN_MS) continue;
      unseen.delete(key);
      d.toast(t("deskUnsure"));
      if (key === openKey) renderMain();
    }
    if (on && openKey && !showsTerm(openKey) && terms.get(openKey)?.alive) void load(openKey);
    forget();
  }, FOLLOW_MS);

  // ---------- data ----------

  async function load(key: string): Promise<void> {
    if (reading.has(key)) return;
    reading.add(key);
    try {
      // A reading that never comes back must not keep every later one from starting.
      let giveUp = 0;
      const slow = new Promise<never>((_, no) => (giveUp = window.setTimeout(() => no(new Error("slow")), READ_MS)));
      const talk = await Promise.race([d.read(key, false, wanted.get(key) ?? FIRST_TURNS), slow]).finally(() => clearTimeout(giveUp));
      errors.delete(key);
      talks.delete(key);
      talks.set(key, talk);
      for (const k of [...talks.keys()]) {
        if (talks.size <= KEEP_TALKS) break;
        if (k !== openKey) talks.delete(k);
      }
    } catch (e) {
      // A conversation that could be read a moment ago stays on screen through one failed read.
      if (!talks.has(key)) errors.set(key, d.explain(e));
    } finally {
      reading.delete(key);
    }
    if (key === openKey) renderMain();
  }

  /** Reads the open conversation again when it changed since it was last read. */
  function follow(): void {
    if (!openKey || showsTerm(openKey)) return;
    const r = rowOf(openKey);
    const have = talks.get(openKey);
    if (!have || (r && r.stamp !== have.stamp)) void load(openKey);
  }

  async function refresh(): Promise<void> {
    if (!on || listing) return;
    listing = true;
    try {
      rows = await d.list();
      listed = true;
      if (openKey) reopen(openKey);
    } catch {
      /* the list on screen stays; the next update tries again */
    } finally {
      listing = false;
    }
    if (!on) return;
    // The open conversation was removed, or its new terminal ended before a conversation came of it.
    if (openKey && listed && !rowOf(openKey) && !runsHere(openKey)) {
      terms.get(openKey)?.el.remove();
      terms.delete(openKey);
      errors.delete(openKey);
      openKey = undefined;
    }
    // The app says the open conversation's tool runs here, but this window is not connected to its
    // terminal (a goodbye that was not its own, a missed start): it joins again, so the chat keeps following.
    const tm = openKey ? terms.get(openKey) : undefined;
    if (openKey && rowOf(openKey)?.here && !tm?.alive && !tm?.joining && !(tm?.endedAt && Date.now() - tm.endedAt < ENDED_MS)) {
      void join(openKey).then(() => renderMain(), () => undefined);
    }
    // Tabs of conversations that are gone close by themselves.
    if (listed) {
      const keep = tabs.filter((k) => rowOf(k) || runsHere(k));
      if (keep.length !== tabs.length) saveList(TABS, (tabs = keep));
    }
    // The desk opens on the last tab, or on the latest conversation of the crew, rather than on nothing.
    if (!openKey) {
      openKey = tabs[tabs.length - 1] ?? (rows.find((r) => memberOf(r)) ?? rows[0])?.key;
      if (openKey) addTab(openKey);
    }
    // The numbers in the top bar follow the list.
    d.onToggle(on);
    render();
    follow();
  }

  /** "Done with these": they leave the lists at the top at once, and the app is told. */
  function ack(keys: string[]): void {
    if (!keys.length) return;
    for (const r of rows) {
      if (!keys.includes(r.key)) continue;
      r.recent = false;
      if (r.state === "waiting" || r.state === "done") r.state = "off";
    }
    render();
    d.onToggle(on);
    void d.ack(keys).then(() => refresh(), (e) => d.toast(d.explain(e)));
  }

  function select(key: string): void {
    if (key !== openKey) {
      openKey = key;
      jump = true;
      moveFor = menuFor = filesFor = undefined;
    }
    addTab(key);
    const r = rowOf(key);
    closed.delete(r?.memberId && memberOf(r) ? r.memberId : NOBODY);
    reopened.delete(key);
    reopen(key);
    render();
    follow();
  }

  /** Conversations already opened the way they were left, since they were last chosen. */
  const reopened = new Set<string>();
  /** Left in its terminal last time: a conversation opens in its terminal again, its tool started when it
   * is not running. Once it is listed, and once each time it is chosen. */
  function reopen(key: string): void {
    const r = rowOf(key);
    if (!r || reopened.has(key)) return;
    reopened.add(key);
    if (modeOf.get(key) === true && !runsHere(key) && !blocked(r)) wantStart.add(key);
  }

  function show(open: boolean): void {
    if (on === open) return;
    on = open;
    root.hidden = !open;
    document.body.classList.toggle("desk", open);
    d.onToggle(open);
    if (open) {
      jump = true;
      render();
      void refresh();
    }
  }

  // ---------- input ----------

  search.addEventListener("input", () => {
    query = search.value;
    renderList();
  });

  toolsEl.addEventListener("change", () => {
    onlyTool = toolsEl.value || undefined;
    renderList();
  });
  // The list of tools for a new conversation floats over the list; a click anywhere else puts it away.
  // The move chooser under a conversation's title behaves the same.
  document.addEventListener("click", (e) => {
    const tgt = e.target as HTMLElement;
    if (filesFor !== undefined && !tgt.closest('[data-act="files"], .desk-files')) {
      filesFor = undefined;
      renderMain();
    }
    if (moveFor !== undefined && !tgt.closest('[data-act="move"], .desk-move')) {
      moveFor = undefined;
      renderMain();
    }
    if (menuFor !== undefined && !tgt.closest('[data-act="menu"], .desk-menu')) {
      menuFor = undefined;
      renderMain();
    }
  });

  tabsEl.addEventListener("click", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-tab],[data-untab]");
    if (el?.dataset.untab) return closeTab(el.dataset.untab);
    if (el?.dataset.tab) select(el.dataset.tab);
  });
  // The tabs scroll sideways with the mouse wheel, since their scrollbar is hidden.
  tabsEl.addEventListener(
    "wheel",
    (e) => {
      if (tabsEl.scrollWidth <= tabsEl.clientWidth || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
      tabsEl.scrollLeft += e.deltaY;
      e.preventDefault();
    },
    { passive: false },
  );
  // A middle click closes a tab, as in a browser.
  tabsEl.addEventListener("auxclick", (e) => {
    const k = (e.target as HTMLElement).closest<HTMLElement>("[data-tab]")?.dataset.tab;
    if (e.button === 1 && k) closeTab(k);
  });

  d.onPopped?.((keys) => {
    const back = [...popped].filter((k) => !keys.includes(k));
    popped = new Set(keys);
    last.head = last.body = "";
    renderMain();
    // A terminal that came back takes the desk's size again.
    for (const k of back) {
      const tm = terms.get(k);
      if (!tm?.mounted || tm.el.hidden || termEl.hidden) continue;
      tm.fit.fit();
      void d.term.resize(tm.key, tm.x.cols, tm.x.rows).catch(() => undefined);
    }
  });

  function popout(key: string): void {
    const r = rowOf(key);
    if (!d.popout || !r || blocked(r)) return;
    // The terminal is what goes to the window, so the conversation is shown as its terminal from now on.
    if (!showsTerm(key)) setMode(key, true);
    d.popout(key, r.isNew ? t("deskNew") : r.title || t("deskUntitled"));
  }

  newBtn.addEventListener("click", () => openNew());
  // The new-conversation window: a click on the dim around it closes it, as Esc does.
  ncEl.addEventListener("mousedown", (e) => {
    if (e.target === ncEl) closeNc();
  });
  ncEl.addEventListener("click", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-nc-tool],[data-nc]");
    if (!el || !nc) return;
    if (el.dataset.ncTool) {
      nc.tool = el.dataset.ncTool;
      return renderNc();
    }
    if (el.dataset.nc === "cancel") return closeNc();
    if (el.dataset.nc === "start") return startNc();
  });
  ncEl.addEventListener("change", (e) => {
    const el = e.target as HTMLSelectElement;
    if (!nc) return;
    if (el.dataset.nc === "who") {
      nc.who = el.value;
      nc.dir = "";
      nc.tool = bestTool(nc.who) ?? "";
      loadDirs(nc.who);
      renderNc();
    } else if (el.dataset.nc === "dir") {
      nc.dir = el.value;
      renderNc();
      if (nc.dir === "other") ncEl.querySelector<HTMLInputElement>("[data-nc=other]")?.focus();
    }
  });
  ncEl.addEventListener("input", (e) => {
    const el = e.target as HTMLInputElement;
    if (nc && el.dataset.nc === "other") nc.other = el.value;
  });
  ncEl.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      return closeNc();
    }
    if (e.key === "Enter" && (e.target as HTMLElement).tagName !== "SELECT" && (e.target as HTMLElement).dataset.nc !== "cancel") {
      e.preventDefault();
      startNc();
    }
  });

  listEl.addEventListener("click", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-key],[data-group],[data-more],[data-new],[data-sort],[data-ack],[data-ack-all]");
    if (!el) return;
    if (el.dataset.ack) return ack([el.dataset.ack]);
    if (el.dataset.ackAll) {
      const live = el.dataset.ackAll === "live";
      const q = fold(query.trim());
      // Exactly what the list under the button holds: the search and the tool choice narrow it too.
      return ack(rows.filter((r) => (!onlyTool || r.tool === onlyTool) && (!q || matches(r, q)) && canAck(r) && !!presenceOf(r) === live).map((r) => r.key));
    }
    if (el.dataset.sort) return d.sort();
    if (el.dataset.new) {
      return openNew(el.dataset.new);
    }
    if (el.dataset.key) return select(el.dataset.key);
    if (el.dataset.more) fullGroups.add(el.dataset.more);
    else if (el.dataset.group) {
      const id = el.dataset.group;
      if (closed.has(id)) closed.delete(id);
      else closed.add(id);
    }
    renderList();
  });

  root.addEventListener("click", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-act]");
    if (!el || !openKey) return;
    switch (el.dataset.act) {
      case "earlier":
        return more();
      case "unfold": {
        const id = el.dataset.turn!;
        if (unfolded.has(id)) unfolded.delete(id);
        else unfolded.add(id);
        return renderMain();
      }
      case "resume":
        menuFor = undefined;
        return d.resume(openKey);
      case "outside":
        menuFor = undefined;
        renderMain();
        return void outside(openKey);
      case "menu":
        menuFor = menuFor === openKey ? undefined : openKey;
        moveFor = undefined;
        return renderMain();
      case "pin":
        menuFor = undefined;
        return togglePin(openKey);
      case "rename":
        menuFor = undefined;
        renaming = openKey;
        renameText = rowOf(openKey)?.title ?? "";
        return renderMain();
      case "rename-cancel":
        renaming = undefined;
        return renderMain();
      case "files":
        filesFor = filesFor === openKey ? undefined : openKey;
        return renderMain();
      case "popout":
        return popout(openKey);
      case "popin":
        return d.popin?.(openKey);
      case "choose":
        return void choose(openKey, Number(el.dataset.n));
      case "handoff":
        return d.handoff?.(el.dataset.id!);
      case "move":
        moveFor = moveFor === openKey ? undefined : openKey;
        menuFor = undefined;
        return renderMain();
      case "move-to":
        moveFor = undefined;
        d.move(openKey, el.dataset.to!);
        return renderMain();
      case "remove":
        menuFor = undefined;
        renderMain();
        return d.remove(openKey);
      case "mode":
        return setMode(openKey, el.dataset.mode === "term");
      case "send":
        return void send(openKey);
      case "ack":
        return ack([openKey]);
      case "steps": {
        const id = el.dataset.turn!;
        if (openSteps.has(id)) openSteps.delete(id);
        else openSteps.add(id);
        return renderMain();
      }
      case "showpic":
        wantedPics.add(el.dataset.pic!);
        return renderMain();
      case "zoom": {
        const id = el.dataset.pic!;
        if (zoomed.has(id)) zoomed.delete(id);
        else zoomed.add(id);
        return renderMain();
      }
      case "reveal":
        return d.reveal(el.dataset.path!);
      case "link":
        return d.openLink?.(el.dataset.url!);
      case "stop": {
        menuFor = undefined;
        const key = openKey;
        wantStart.delete(key);
        void d.term.close(key).catch(() => undefined);
        return renderMain();
      }
      case "person":
        return d.openPerson(el.dataset.id!);
    }
  });

  footEl.addEventListener("input", (e) => {
    const el = e.target as HTMLTextAreaElement;
    if (el.id === "deskInput" && openKey) drafts.set(openKey, el.value);
  });
  headEl.addEventListener("input", (e) => {
    if ((e.target as HTMLElement).id === "deskRename") renameText = (e.target as HTMLInputElement).value;
  });
  headEl.addEventListener("keydown", (e) => {
    if ((e.target as HTMLElement).id === "deskRename" && e.key === "Escape") {
      e.preventDefault();
      renaming = undefined;
      renderMain();
    }
  });
  headEl.addEventListener("submit", (e) => {
    e.preventDefault();
    const key = renaming;
    if (!key || !d.rename) return;
    const title = renameText.trim();
    renaming = undefined;
    // Shown at once; the app keeps it, or says why not.
    const r = rowOf(key);
    if (r && title) r.title = title;
    renderMain();
    renderList();
    void d.rename(key, title).catch((err) => d.toast(d.explain(err)));
  });
  footEl.addEventListener("keydown", (e) => {
    if ((e.target as HTMLElement).id !== "deskInput" || e.key !== "Enter" || e.shiftKey || e.isComposing || !openKey) return;
    e.preventDefault();
    void send(openKey);
  });

  // ---------- command palette ----------

  /** One thing the palette can do. */
  interface PalItem { label: string; sub?: string; run: () => void }
  const pal = document.createElement("div");
  pal.className = "palette";
  pal.hidden = true;
  pal.innerHTML = `<div class="pal-box" role="dialog" aria-modal="true"><input class="pal-in" type="text" spellcheck="false" autocomplete="off"/><ul class="pal-l" role="listbox"></ul><div class="pal-keys small muted"></div></div>`;
  document.body.appendChild(pal);
  const palIn = pal.querySelector<HTMLInputElement>(".pal-in")!;
  const palList = pal.querySelector<HTMLElement>(".pal-l")!;
  let palItems: PalItem[] = [];
  let palAt = 0;

  /** Everything the palette offers for what was typed: conversations, people, and the desk's own actions. */
  function palFind(q: string): PalItem[] {
    const f = fold(q.trim());
    const out: PalItem[] = [];
    const hit = (s: string) => !f || fold(s).includes(f);
    const newTalk = (id?: string) => {
      show(true);
      openNew(id);
    };
    if (hit(t("deskNew"))) out.push({ label: `+ ${t("deskNew")}`, sub: "Ctrl+N", run: () => newTalk() });
    // With nothing typed: the open tabs, then what is going on now.
    const found = f ? rows.filter((r) => matches(r, f)) : [...tabs.map(rowOf).filter((r): r is DeskRow => !!r), ...rows.filter((r) => presenceOf(r) && !tabs.includes(r.key))];
    for (const r of found.slice(0, 8)) {
      const m = memberOf(r);
      out.push({ label: r.title || t("deskUntitled"), sub: [m?.name ?? t("deskNobody"), toolName(r.tool), ago(r.lastAt ?? undefined)].filter(Boolean).join(" · "), run: () => (show(true), select(r.key)) });
    }
    for (const m of d.members()) {
      if (!f || !hit(`${m.name} ${m.role}`)) continue;
      out.push({ label: t("deskNewFor", { name: m.name }), sub: m.role, run: () => newTalk(m.id) });
      out.push({ label: t("deskPerson", { name: m.name }), sub: m.role, run: () => d.openPerson(m.id) });
    }
    const r = rowOf(openKey);
    if (on && r && !r.isNew) {
      if (d.popout && !blocked(r) && hit(t("deskPopout"))) out.push({ label: t("deskPopout"), sub: "Ctrl+Shift+O", run: () => popout(r.key) });
      if (hit(pins.has(r.key) ? t("deskUnpin") : t("deskPin"))) out.push({ label: pins.has(r.key) ? t("deskUnpin") : t("deskPin"), sub: r.title, run: () => togglePin(r.key) });
    }
    if (hit(t(on ? "palOffice" : "palDesk"))) out.push({ label: t(on ? "palOffice" : "palDesk"), sub: "Ctrl+`", run: () => show(!on) });
    return out.slice(0, PALETTE_ROWS);
  }

  function palDraw(): void {
    palAt = Math.max(0, Math.min(palAt, palItems.length - 1));
    palList.innerHTML = palItems.length
      ? palItems.map((it, i) => `<li role="option" aria-selected="${i === palAt}" class="${i === palAt ? "on" : ""}" data-pal="${i}"><b>${esc(it.label)}</b>${it.sub ? ` <span class="small muted">${esc(it.sub)}</span>` : ""}</li>`).join("")
      : `<li class="muted small">${esc(t("deskNoMatch"))}</li>`;
    palList.querySelector(".on")?.scrollIntoView({ block: "nearest" });
  }

  function palOpen(): void {
    if (!d.ready()) return;
    pal.hidden = false;
    palIn.placeholder = t("palPh");
    pal.querySelector(".pal-keys")!.textContent = t("palKeys");
    palIn.value = "";
    palItems = palFind("");
    palAt = 0;
    palDraw();
    palIn.focus();
  }

  function palClose(): void {
    pal.hidden = true;
  }

  function palRun(i: number): void {
    const it = palItems[i];
    palClose();
    it?.run();
  }

  palIn.addEventListener("input", () => {
    palItems = palFind(palIn.value);
    palAt = 0;
    palDraw();
  });
  palIn.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      palAt += e.key === "ArrowDown" ? 1 : -1;
      return palDraw();
    }
    if (e.key === "Enter") {
      e.preventDefault();
      return palRun(palAt);
    }
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      palClose();
    }
  });
  pal.addEventListener("mousedown", (e) => {
    const li = (e.target as HTMLElement).closest<HTMLElement>("[data-pal]");
    if (li) {
      e.preventDefault();
      return palRun(Number(li.dataset.pal));
    }
    if (e.target === pal) palClose();
  });

  document.addEventListener("keydown", (e) => {
    if (e.ctrlKey && !e.altKey && !e.shiftKey && e.code === "Backquote") {
      if (!d.ready()) return;
      e.preventDefault();
      return show(!on);
    }
    const inTerm = !!(e.target as HTMLElement | null)?.closest?.(".term-host");
    // Ctrl+K finds anything, from the office too; inside a terminal it belongs to the tool.
    if (e.ctrlKey && !e.altKey && !e.shiftKey && e.code === "KeyK" && !inTerm) {
      e.preventDefault();
      return pal.hidden ? palOpen() : palClose();
    }
    // Ctrl+N starts a new conversation from the office too; inside a terminal it is the tool's own key.
    if (e.ctrlKey && !e.altKey && !e.shiftKey && !inTerm && e.code === "KeyN" && pal.hidden) {
      if (!d.ready()) return;
      e.preventDefault();
      return openNew();
    }
    if (!on || !pal.hidden) return;
    // Ctrl+1…9: the tabs, in order.
    const digit = /^Digit([1-9])$/.exec(e.code);
    if (e.ctrlKey && !e.altKey && !e.shiftKey && digit) {
      e.preventDefault();
      const k = tabs[Number(digit[1]) - 1];
      if (k) select(k);
      return;
    }
    if (e.ctrlKey && e.shiftKey && !e.altKey && e.code === "KeyO") {
      e.preventDefault();
      if (openKey) popout(openKey);
      return;
    }
    // Ctrl+W is the tool's own key inside a terminal.
    if (e.ctrlKey && !e.altKey && !e.shiftKey && !inTerm && e.code === "KeyW") {
      e.preventDefault();
      if (openKey) closeTab(openKey);
      return;
    }
    if (e.ctrlKey && !e.altKey && !e.shiftKey && e.code === "Period") {
      e.preventDefault();
      const r = rowOf(openKey);
      if (openKey && r && !blocked(r)) setMode(openKey, !showsTerm(openKey));
      return;
    }
    if (e.key === "Escape") {
      // In a terminal Escape belongs to the tool. Elsewhere it only clears the search: leaving the desk
      // takes the Office tab or Ctrl+`, so a stray Escape while reading does not throw the person out.
      if (inTerm || !query || document.querySelector(".askback")) return;
      e.preventDefault();
      search.value = query = "";
      return renderList();
    }
    if (e.ctrlKey && !e.altKey && !inTerm && e.key.toLowerCase() === "f") {
      e.preventDefault();
      search.focus();
      return search.select();
    }
    if (e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
      e.preventDefault();
      if (!order.length) return;
      const i = openKey ? order.indexOf(openKey) : -1;
      const next = order[Math.max(0, Math.min(order.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)))]!;
      select(next);
      listEl.querySelector(".dr.on")?.scrollIntoView({ block: "nearest" });
    }
  });

  return {
    open(key, start) {
      show(true);
      if (!key) return;
      if (start) {
        remember(key, true);
        wantStart.add(key);
      }
      select(key);
    },
    counts() {
      const n: Record<string, number> = { working: 0, waiting: 0, done: 0 };
      for (const r of rows) {
        const p = presenceOf(r);
        if (p) n[p] = (n[p] ?? 0) + 1;
      }
      return n;
    },
    newTalk: () => openNew(),
    startNew,
    startJob: (id, memberId) => (d.jobStart ? begin(memberId, (cols, rows) => d.jobStart!(id, cols, rows)) : Promise.resolve(false)),
    openMember(id) {
      show(true);
      query = "";
      search.value = "";
      closed.delete(id);
      fullGroups.add(id);
      render();
      void refresh();
      const head = [...listEl.querySelectorAll<HTMLElement>("[data-group]")].find((x) => x.dataset.group === id);
      head?.scrollIntoView({ block: "nearest" });
    },
    close: () => show(false),
    toggle: () => show(!on),
    isOpen: () => on,
    update() {
      if (!on) return;
      render();
      void refresh();
    },
    running: () => [...terms.values()].filter((tm) => tm.alive).length,
  };
}
