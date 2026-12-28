// Scenarios for writing to a conversation from the desk's chat: the real desk and the real terminal
// widget, against a scripted stand-in for the app and for the AI tool. Each scenario is one page
// load (`?s=name`); `run.mjs` loads them all in a headless browser and reads the result off the page.
import { initDesk, type DeskDeps, type DeskRow, type DeskTalk, type DeskTurn, type TermData, type TermJoin } from "../src/desk.js";
import { t } from "../src/i18n.js";

const KEY = "codex:a";
const OTHER = "codex:b";
const TEXT = "please run the play test";
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The stand-in for a tool running in a terminal. */
interface Pty {
  print(text: string): void;
  /** Called with everything typed into the terminal. */
  onInput(fn: (data: string) => void): void;
  exit(): void;
  /** Adds a message to the conversation's history file. */
  say(role: string, text: string, key?: string): void;
  /** Whether typed messages are taken. A tool that is not ready drops them. */
  ready: boolean;
  /** The tool takes typed text, not pastes. */
  plain?: boolean;
  /** Tells the window the tool closed although it keeps running. */
  lie(): void;
}

interface Scenario {
  what: string;
  /** How long the app takes to start the terminal. */
  openMs?: number;
  openError?: string;
  /** What the tool does once it runs. Taking a typed message and writing it to the history is built in. */
  tool?: (pty: Pty, world: World) => void;
  /** What the person does besides typing a message and pressing Send. */
  person?: (world: World) => Promise<void>;
  /** How long the scenario runs, in ms. */
  runs?: number;
  /** The outcome that is right for this scenario; "none": no message is sent, only `person` checks. */
  expect: "delivered" | "refused" | "unsure" | "none";
  /** Runs before the desk starts (what this computer remembers). */
  before?: () => void;
  /** The conversation already holds this many more messages. */
  turns?: number;
  /** Text that must be in the chat at the end. */
  mustShow?: string;
  /** The conversation already holds this many screenshots, one per answer. */
  pictures?: number;
}

interface World {
  desk: ReturnType<typeof initDesk>;
  /** Messages the tool received, complete and entered. */
  got: string[];
  toasts: string[];
  /** Makes the next reading of the history hang, fail, or behave. */
  reads: "ok" | "hang-once" | "fail-once";
  /** Sends a stale "the tool closed" for the conversation, as an earlier terminal's late goodbye. */
  staleExit(): void;
  closeTerm(): void;
  send(text: string): void;
  click(sel: string): void;
  /** Pictures the desk asked the app for. */
  pictureAsks: string[];
  /** How many latest messages each reading asked for. */
  readAsks: (number | undefined)[];
  /** Whether a terminal was started for the conversation. */
  started(): boolean;
  /** Names the person gave conversations. */
  renames: [string, string][];
}

const scenarios: Record<string, Scenario> = {
  quick: { what: "The tool starts, prints its screen and goes quiet", tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300), expect: "delivered" },
  silent: { what: "The tool starts and prints nothing at all", tool: (p) => void (p.plain = true), runs: 45_000, expect: "delivered" },
  spinner: {
    what: "The tool never stops printing (an animation on its screen)",
    tool: (p) => {
      p.plain = true;
      setInterval(() => p.print("\r⠋ thinking"), 400);
    },
    runs: 45_000,
    expect: "delivered",
  },
  asks: {
    what: "The tool asks the terminal where the cursor is and waits for the answer before it starts",
    tool: (p) => {
      p.ready = false;
      setTimeout(() => p.print("\x1b[6n"), 100);
      p.onInput((data) => {
        if (p.ready || !/\x1b\[\d+;\d+R/.test(data)) return;
        p.ready = true;
        p.print("codex ready\r\n> \x1b[?2004h");
      });
    },
    expect: "delivered",
  },
  slowReady: {
    what: "The tool shows a screen early but takes input only five seconds later",
    tool: (p) => {
      p.ready = false;
      setTimeout(() => p.print("loading…\r\n"), 300);
      setTimeout(() => {
        p.ready = true;
        p.print("codex ready\r\n> \x1b[?2004h");
      }, 5000);
    },
    runs: 45_000,
    expect: "delivered",
  },
  noPasteMode: {
    what: "A tool that never says its input box is on: it prints its screen and goes quiet",
    tool: (p) => {
      p.plain = true;
      setTimeout(() => p.print("ready\r\n> "), 300);
    },
    expect: "delivered",
  },
  lostTouch: {
    what: "The window loses touch with a terminal that keeps running, and the tool answers later",
    tool: (p) => {
      setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300);
      setTimeout(() => p.lie(), 7000);
      setTimeout(() => p.say("assistant", "The play test passed."), 20_000);
    },
    runs: 45_000,
    mustShow: "The play test passed.",
    expect: "delivered",
  },
  slowOpen: { what: "The app takes eight seconds to start the terminal", openMs: 8000, tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300), expect: "delivered" },
  briefFirst: {
    what: "The tool starts with the member's brief and answers that first",
    tool: (p) => {
      p.print("\x1b[?2004h");
      const spin = setInterval(() => p.print("\r⠋ reading the brief"), 300);
      setTimeout(() => p.say("person", "Read your brief first."), 2000);
      setTimeout(() => {
        clearInterval(spin);
        p.say("assistant", "I have read it.");
        p.print("\r\n> ");
      }, 9000);
    },
    runs: 45_000,
    expect: "delivered",
  },
  staleExit: {
    what: "An earlier terminal of the same conversation says goodbye after the new one has started",
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    person: async (w) => {
      await sleep(1200);
      w.staleExit();
    },
    expect: "delivered",
  },
  exitEarly: { what: "The tool closes a second after it starts", tool: (p) => void setTimeout(() => p.exit(), 1000), expect: "refused" },
  openFails: { what: "The tool cannot be started", openError: "not-installed:codex", expect: "refused" },
  readHangs: {
    what: "One reading of the history never comes back",
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    person: async (w) => {
      await sleep(3000);
      w.reads = "hang-once";
    },
    runs: 45_000,
    expect: "delivered",
  },
  readFails: {
    what: "One reading of the history fails",
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    person: async (w) => {
      await sleep(3000);
      w.reads = "fail-once";
    },
    expect: "delivered",
  },
  lookAway: {
    what: "The person opens another conversation while the tool starts, then comes back",
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    person: async (w) => {
      await sleep(500);
      w.click(`[data-key="${OTHER}"]`);
      await sleep(6000);
      w.click(`[data-key="${KEY}"]`);
    },
    expect: "delivered",
  },
  peekTerminal: {
    what: "The person looks at the terminal while the tool starts, then goes back to the chat",
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    person: async (w) => {
      await sleep(800);
      w.click('[data-mode="term"]');
      await sleep(1500);
      w.click('[data-mode="chat"]');
    },
    expect: "delivered",
  },
  closedMeanwhile: {
    what: "The person closes the terminal while the message is on its way",
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    person: async (w) => {
      await sleep(1000);
      w.closeTerm();
    },
    expect: "refused",
  },
  secondMessage: {
    what: "A second message to a tool that already runs here",
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    person: async (w) => {
      await sleep(9000);
      w.send("and one more thing");
    },
    expect: "delivered",
  },
  permission: {
    what: "The tool asks on its screen whether it may run something; the person answers in the chat",
    tool: (p) => {
      setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300);
      setTimeout(
        () =>
          p.print(
            "\r\n╭──────────────────────────────╮\r\n│ Bash command                 │\r\n│   npm test                   │\r\n│ Do you want to proceed?      │\r\n│ ❯ 1. Yes                     │\r\n│   2. Yes, and don't ask again│\r\n│   3. No                      │\r\n╰──────────────────────────────╯\r\n  Esc to cancel\r\n",
          ),
        4000,
      );
      let downs = 0;
      p.onInput((d) => {
        if (d === "\x1b[B") downs++;
        if (d === "\r" && downs) {
          p.say("assistant", downs === 1 ? "Allowed from now on." : `Wrong answer: ${downs} down.`);
          p.print("\r\n> ");
        }
      });
    },
    person: async (w) => {
      await sleep(Number(new URLSearchParams(location.search).get("hold") ?? 6500));
      const card = document.querySelector(".turn.asks");
      if (!card?.textContent?.includes("Do you want to proceed?") || card.querySelectorAll('[data-act="choose"]').length !== 3) w.toasts.push("the question was not shown in the chat");
      w.click('[data-act="choose"][data-n="1"]');
      await sleep(400);
      if (document.querySelector(".turn.asks")) w.toasts.push("the question stayed after it was answered");
    },
    mustShow: "Allowed from now on.",
    expect: "delivered",
  },
  numberedAnswer: {
    what: "The AI answers with a numbered list; that is not taken for a question",
    tool: (p) => {
      setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300);
      setTimeout(() => p.print("\r\nNext steps:\r\n1. Run the tests\r\n2. Fix the menu\r\n3. Ship it\r\n> "), 3000);
    },
    person: async (w) => {
      await sleep(5000);
      if (document.querySelector(".turn.asks")) w.toasts.push("a numbered answer was shown as a question");
    },
    expect: "delivered",
  },
  manyPictures: {
    what: "A conversation full of screenshots: only the newest are fetched and kept, earlier ones on a click",
    pictures: 60,
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    person: async (w) => {
      await sleep(4000);
      const problem = (s: string) => void w.toasts.push(s);
      const shown = document.querySelectorAll(".turn .pic img").length;
      const later = document.querySelectorAll('[data-act="showpic"]').length;
      if (shown !== 24) problem(`${shown} pictures shown by themselves, not the newest 24`);
      // Only the latest messages are read; their earlier pictures wait for a click.
      const loaded = [...document.querySelectorAll(".turn")].filter((el) => el.textContent!.includes("Screenshot")).length;
      if (later !== loaded - 24 || loaded < 30) problem(`${later} earlier pictures offered on a click of ${loaded} read`);
      const asked = w.pictureAsks.length;
      if (new Set(w.pictureAsks).size !== asked) problem("a picture was fetched twice");
      await sleep(6000);
      if (w.pictureAsks.length !== asked) problem(`pictures kept being fetched: ${asked} then ${w.pictureAsks.length}`);
      w.click('[data-act="showpic"]');
      await sleep(1000);
      if (document.querySelectorAll(".turn .pic img").length !== 25) problem("an earlier picture did not show on a click");
    },
    expect: "delivered",
  },
  scrollBack: {
    what: "A long conversation opens with its latest messages; scrolling to the top brings earlier ones and keeps the place",
    turns: 150,
    runs: 6000,
    expect: "none",
    person: async (w) => {
      const problem = (x: string) => void w.toasts.push(x);
      await sleep(1500);
      const first = document.querySelectorAll(".turn").length;
      if (first !== 40) problem(`opened with ${first} messages, not the latest 40`);
      if (w.readAsks[0] !== 40) problem(`the first reading asked for ${w.readAsks[0]}`);
      const body = document.getElementById("deskBody")!;
      const reading = [...document.querySelectorAll<HTMLElement>(".turn")][0]!;
      body.scrollTop = 0;
      body.dispatchEvent(new Event("scroll"));
      await sleep(1500);
      const now = document.querySelectorAll(".turn").length;
      if (now !== 100) problem(`after scrolling back ${now} messages, not 100`);
      if (reading.isConnected || body.scrollTop < 200) {
        const same = [...document.querySelectorAll<HTMLElement>(".turn")].find((el) => el.textContent === reading.textContent);
        if (!same || Math.abs(same.getBoundingClientRect().top - body.getBoundingClientRect().top) > 150) problem("the place being read jumped");
      }
    },
  },
  letsGo: {
    what: "Behind its terminal a conversation is not read; after a minute it is let go and read again when shown",
    turns: 100,
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    runs: 80_000,
    expect: "none",
    person: async (w) => {
      await sleep(1500);
      w.click('[data-mode="term"]');
      await sleep(3000);
      const reads = w.readAsks.length;
      await sleep(65_000);
      if (w.readAsks.length !== reads) w.toasts.push(`read ${w.readAsks.length - reads} times behind the terminal`);
      w.click('[data-mode="chat"]');
      await sleep(1500);
      // Shown again while its tool runs: read now, and every little while after (each time the latest 40).
      if (w.readAsks.length === reads || w.readAsks.slice(reads).some((n) => n !== 40)) w.toasts.push(`not read again from the latest 40 when shown: ${JSON.stringify(w.readAsks.slice(reads))}`);
      if (document.querySelectorAll(".turn").length !== 40) w.toasts.push(`${document.querySelectorAll(".turn").length} messages shown`);
    },
  },
  renames: {
    what: "A conversation is named by hand from its menu; Escape leaves the name as it was",
    runs: 4000,
    expect: "none",
    person: async (w) => {
      const problem = (x: string) => void w.toasts.push(x);
      await sleep(1000);
      const h2 = () => document.querySelector(".desk-title h2")?.textContent ?? "";
      const before = h2();
      w.click('[data-act="menu"]');
      await sleep(200);
      w.click('[data-act="rename"]');
      await sleep(200);
      const inp = document.getElementById("deskRename") as HTMLInputElement | null;
      if (!inp) return problem("no name field");
      if (inp.value !== before) problem(`the field starts with "${inp.value}", not the name`);
      inp.value = "My own name";
      inp.dispatchEvent(new Event("input", { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await sleep(200);
      if (h2() !== before || w.renames.length) problem("Escape changed the name");
      w.click('[data-act="menu"]');
      await sleep(200);
      w.click('[data-act="rename"]');
      await sleep(200);
      const again = document.getElementById("deskRename") as HTMLInputElement;
      again.value = "  My own name ";
      again.dispatchEvent(new Event("input", { bubbles: true }));
      again.form!.requestSubmit();
      await sleep(300);
      if (JSON.stringify(w.renames) !== JSON.stringify([[KEY, "My own name"]])) problem(`asked to rename: ${JSON.stringify(w.renames)}`);
      if (h2() !== "My own name") problem(`shows "${h2()}"`);
      if (![...document.querySelectorAll(".dr-t")].some((el) => el.textContent?.includes("My own name"))) problem("the list still shows the old name");
    },
  },
  remembersTerminal: {
    what: "A conversation left in its terminal opens in its terminal again after a restart, its tool started",
    before: () => localStorage.setItem("crewroom.deskModes", JSON.stringify({ [KEY]: true })),
    tool: (p) => void setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300),
    runs: 4000,
    expect: "none",
    person: async (w) => {
      await sleep(2500);
      if (!w.started()) w.toasts.push("its tool was not started");
      if (!document.querySelector('[data-mode="term"].on')) w.toasts.push("it did not open as its terminal");
      w.click('[data-mode="chat"]');
      await sleep(500);
      if (JSON.parse(localStorage.getItem("crewroom.deskModes") ?? "{}")[KEY] !== false) w.toasts.push("switching to the chat was not remembered");
      localStorage.removeItem("crewroom.deskModes");
    },
  },
  notWritten: { what: "The tool takes the message but never writes it to its history", tool: (p, w) => { p.ready = false; p.onInput((d) => void (d === "\r" && w.got.push(TEXT))); setTimeout(() => p.print("codex ready\r\n> \x1b[?2004h"), 300); }, runs: 110_000, expect: "unsure" },
};

async function run(name: string, sc: Scenario): Promise<Record<string, unknown>> {
  try {
    localStorage.setItem("crewroom.deskView", "chat");
  } catch {
    /* the harness then cannot run; the page says so by having no result */
  }
  const shots: DeskTurn[] = Array.from({ length: sc.pictures ?? 0 }, (_, i) => ({ role: "assistant", text: `Screenshot ${i}`, pictures: [{ path: `C:\\shots\\s${i}.png` }] }));
  const history = new Map<string, DeskTurn[]>([
    [KEY, [...Array.from({ length: sc.turns ?? 0 }, (_, i): DeskTurn => ({ role: i % 2 ? "assistant" : "person", text: `Earlier message ${i}` })), { role: "person", text: "The character slides." }, { role: "assistant", text: "Fixed." }, ...shots]],
    [OTHER, [{ role: "person", text: "Hello" }, { role: "assistant", text: "Hi." }]],
  ]);
  const started = Date.now();
  const at = () => Date.now() - started;
  const log: string[] = [];
  const note = (s: string) => void log.push(`${String(at()).padStart(6)} ${s}`);

  // ---- the stand-in app: terminals by key ----
  let dataFn: (e: TermData) => void = () => undefined;
  let exitFn: (e: { key: string; id?: number }) => void = () => undefined;
  interface Live { id: number; back: string; end: number; inputs: ((d: string) => void)[]; openedAt: number }
  const live = new Map<string, Live>();
  let ids = 0;
  let typed = "";
  const world = { got: [] as string[], toasts: [] as string[], reads: "ok", pictureAsks: [] as string[], readAsks: [] as (number | undefined)[], renames: [] as [string, string][] } as World;

  function startTool(key: string): Live {
    const l: Live = { id: ++ids, back: "", end: 0, inputs: [], openedAt: at() };
    live.set(key, l);
    note(`terminal ${l.id} started`);
    const pty: Pty = {
      ready: true,
      print(text) {
        if (live.get(key) !== l) return;
        l.back += text;
        l.end += text.length;
        dataFn({ key, data: text, end: l.end, id: l.id } as TermData);
      },
      onInput: (fn) => void l.inputs.push(fn),
      exit() {
        if (live.get(key) !== l) return;
        live.delete(key);
        note(`terminal ${l.id} closed by the tool`);
        exitFn({ key, id: l.id });
      },
      lie() {
        note(`the window is told terminal ${l.id} closed, but it runs on`);
        exitFn({ key, id: l.id });
      },
      say(role, text, k = key) {
        history.get(k)!.push({ role, text });
        note(`history: ${role} "${text}"`);
      },
    };
    // Built in: a message pasted and entered is taken when the tool is ready, written to the history and answered.
    l.inputs.push((data) => {
      typed += data;
      const plain = pty.plain && typed.endsWith("\r") && !typed.includes("\x1b") ? ["", typed.slice(0, -1)] : null;
      const m = pty.plain ? plain : /\x1b\[200~([\s\S]*?)\x1b\[201~\r/.exec(typed);
      if (!m) return;
      typed = "";
      if (!pty.ready) return note(`the tool was not ready and lost "${m[1]}"`);
      world.got.push(m[1]!);
      note(`the tool took "${m[1]}"`);
      setTimeout(() => pty.say("person", m[1]!), 400);
      setTimeout(() => pty.say("assistant", "On it."), 1500);
    });
    sc.tool?.(pty, world);
    return l;
  }

  const rows = (): DeskRow[] =>
    [KEY, OTHER].map((key) => {
      const turns = history.get(key)!;
      return { key, tool: "codex", memberId: null, title: key === KEY ? "Character controller" : "Another one", userMessages: turns.filter((x) => x.role === "person").length, assistantMessages: 1, models: [], stamp: String(turns.length), here: live.has(key), state: "off" };
    });

  const deps: DeskDeps = {
    list: async () => rows(),
    async read(key, all, latest): Promise<DeskTalk> {
      world.readAsks.push(latest);
      const mode = world.reads;
      if (mode !== "ok") {
        world.reads = "ok";
        note(`reading the history: ${mode}`);
        if (mode === "hang-once") return new Promise(() => undefined);
        throw new Error("gone");
      }
      const turns = history.get(key)!;
      const from = all || !latest ? 0 : Math.max(0, turns.length - latest);
      return { key, stamp: String(turns.length), total: turns.length, from, turns: turns.slice(from).map((x) => ({ ...x })) };
    },
    members: () => [],
    ready: () => true,
    explain: (e) => (e instanceof Error ? e.message : String(e)),
    toast(text) {
      world.toasts.push(text);
      note(`toast: ${text}`);
    },
    term: {
      async open(key): Promise<TermJoin> {
        await sleep(sc.openMs ?? 30);
        if (sc.openError) throw new Error(sc.openError);
        const had = live.get(key);
        const l = had ?? startTool(key);
        return { replay: l.back, end: l.end, fresh: !had, id: l.id } as TermJoin;
      },
      async write(key, data) {
        const l = live.get(key);
        if (!l) throw new Error("term-closed");
        for (const fn of l.inputs) fn(data);
      },
      resize: async () => undefined,
      async close(key) {
        const l = live.get(key);
        if (!l) return;
        live.delete(key);
        note(`terminal ${l.id} closed by the person`);
        setTimeout(() => exitFn({ key, id: l.id }), 50);
      },
      onData: (fn) => void (dataFn = fn),
      onExit: (fn) => void (exitFn = fn),
      onMoved: () => undefined,
    },
    picture: async (path: string) => {
      world.pictureAsks.push(path);
      return "data:image/gif;base64,R0lGODlhAQABAAAAACw=";
    },
    reveal: () => undefined,
    ack: async () => undefined,
    resume: () => undefined,
    tools: () => [],
    newTerm: async () => ({ key: "" }),
    remove: () => undefined,
    move: () => undefined,
    rename: async (key, title) => void world.renames.push([key, title]),
    moveOptions: () => [],
    sort: () => undefined,
    pending: () => 0,
    openPerson: () => undefined,
    onToggle: () => undefined,
  };

  world.started = () => live.has(KEY);
  sc.before?.();
  const desk = initDesk(deps);
  world.desk = desk;
  world.click = (sel) => {
    note(`the person clicks ${sel}`);
    document.querySelector<HTMLElement>(sel)?.click();
  };
  world.staleExit = () => {
    note("a goodbye from an earlier terminal arrives");
    exitFn({ key: KEY, id: 0 });
  };
  world.closeTerm = () => void deps.term.close(KEY);
  world.send = (text) => {
    const input = document.getElementById("deskInput") as HTMLTextAreaElement | null;
    if (!input) return note("there is no box to write in");
    input.value = text;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    note(`the person sends "${text}"`);
    document.querySelector<HTMLElement>('[data-act="send"]')?.click();
  };

  desk.open(KEY);
  for (let i = 0; i < 40 && !document.querySelector(".turn"); i++) await sleep(50);
  // The app's regular news, which makes the desk read its list again.
  setInterval(() => desk.update(), 3000);

  // ---- watching what the person would see ----
  const problems = new Set<string>();
  let lastLabel = "";
  const sending = t("deskSending");
  const watch = setInterval(() => {
    const onKey = document.querySelector(".dr.on")?.getAttribute("data-key") === KEY;
    const bubble = onKey ? document.querySelector(".turn.unseen") : null;
    const label = bubble ? (bubble.querySelector(".small")?.textContent ?? "") : "";
    if (onKey && label !== lastLabel) {
      note(label ? `the message says: ${label}` : "the waiting message is gone");
      lastLabel = label;
    }
    const l = live.get(KEY);
    if (label && label !== sending && l && at() - l.openedAt > 1500) problems.add("says the tool is still starting while its terminal has been running for a while");
    const shown = [...document.querySelectorAll(".turn:not(.unseen) .turn-t")].some((el) => el.textContent === TEXT);
    const written = history.get(KEY)!.some((x) => x.text === TEXT);
    if (onKey && !bubble && asked && !shown && !world.toasts.length && sc.expect === "delivered" && !isTerm()) problems.add("the message is nowhere on screen: not waiting, not in the conversation");
    if (onKey && written && !shown && !isTerm() && at() - writtenAt() > 6000) problems.add("the message is in the history but the chat does not show it");
  }, 200);
  const isTerm = () => !!document.querySelector('[data-mode="term"].on');
  let wroteAt = 0;
  const writtenAt = () => {
    if (!wroteAt && history.get(KEY)!.some((x) => x.text === TEXT)) wroteAt = at();
    return wroteAt || at();
  };
  let asked = false;

  if (sc.expect !== "none") {
    world.send(TEXT);
    asked = true;
  }
  const acting = sc.person?.(world);
  await sleep(sc.runs ?? 25_000);
  await Promise.race([acting, sleep(0)]);
  clearInterval(watch);

  // ---- the verdict ----
  const first = world.got.filter((x) => x === TEXT).length;
  const written = history.get(KEY)!.some((x) => x.text === TEXT);
  const shown = [...document.querySelectorAll(".turn:not(.unseen) .turn-t")].some((el) => el.textContent === TEXT);
  const waiting = !!document.querySelector(".turn.unseen");
  const draft = (document.getElementById("deskInput") as HTMLTextAreaElement | null)?.value ?? "";
  if (sc.expect === "delivered") {
    if (first === 0) problems.add("the tool never got the message");
    if (first > 1) problems.add(`the tool got the message ${first} times`);
    if (written && !shown) problems.add("the message is in the history but the chat does not show it");
    if (waiting) problems.add("the message still shows as waiting at the end");
    if (world.toasts.length) problems.add(`an error was shown: ${world.toasts.join(" | ")}`);
    if (sc.mustShow && ![...document.querySelectorAll(".turn .turn-t")].some((el) => el.textContent === sc.mustShow)) problems.add(`the chat does not show "${sc.mustShow}"`);
  } else if (sc.expect === "refused") {
    if (first) problems.add("the tool got a message that should not have arrived");
    if (!world.toasts.length) problems.add("nothing told the person that it did not work");
    if (waiting) problems.add("the message still shows as waiting at the end");
    if (draft !== TEXT) problems.add("the text was not put back into the box");
  } else if (sc.expect === "none") {
    for (const x of world.toasts) problems.add(x);
  } else {
    if (!world.toasts.includes(t("deskUnsure"))) problems.add("nothing told the person the message does not show in the history");
    if (waiting) problems.add("the message still shows as waiting at the end");
  }
  return { name, what: sc.what, ok: problems.size === 0, problems: [...problems], log };
}

const name = new URLSearchParams(location.search).get("s") ?? "";
const out = document.getElementById("result")!;
if (name === "") out.textContent = JSON.stringify({ names: Object.keys(scenarios) });
else if (!scenarios[name]) out.textContent = JSON.stringify({ name, ok: false, problems: ["no such scenario"], log: [] });
else
  run(name, scenarios[name]!).then(
    (r) => void (out.textContent = JSON.stringify(r)),
    (e) => void (out.textContent = JSON.stringify({ name, ok: false, problems: [`the harness broke: ${e instanceof Error ? e.stack : e}`], log: [] })),
  );
window.addEventListener("error", (e) => void (out.dataset.error = `${out.dataset.error ?? ""}${e.message}\n`));
window.addEventListener("unhandledrejection", (e) => void (out.dataset.error = `${out.dataset.error ?? ""}${String(e.reason)}\n`));
