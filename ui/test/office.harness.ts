// Scenarios for rooms, visits and questions in the office: the real window (app.ts and the real scene)
// against a stand-in for the app behind it. The person's part is done as a person does it: typing a
// room's name, pressing the buttons, clicking a desk, picking a room from the list. What the AI tools'
// helper would write to the visit log is handed to the window the way the app hands it over. Each
// scenario is one page load (`?s=name`); `run.mjs` loads them all in a headless browser.
import type { Api, View, Visit } from "../src/app.js";
import { demoApi } from "../src/demo.js";
import { t } from "../src/i18n.js";
import { sceneProbe, type SceneProbe } from "../src/office.js";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

interface World {
  /** What the window asked the app to do, in order. */
  calls: string[];
  /** Hands the window a new line of the visit log, as the app does after reading the file. */
  log(v: Omit<Visit, "at">): void;
  probe(): SceneProbe;
  /** Waits until `fn` gives something; a problem is noted when it never does. */
  until<T>(what: string, fn: () => T | undefined | false | null, ms?: number): Promise<T | undefined>;
  check(ok: unknown, problem: string): void;
  note(line: string): void;
  click(sel: string): boolean;
  clickDesk(id: string): void;
  type(id: string, text: string): void;
  pick(sel: string, value: string): void;
  panel(): string;
  toast(): string;
  zone(key: string): SceneProbe["zones"][number] | undefined;
}

interface Scenario {
  what: string;
  /** Rooms that are open when the window starts, and who sits in them. */
  rooms?: { id: string; name: string; who: string[] }[];
  /** Lines already in the visit log when the window starts. */
  history?: Visit[];
  run(w: World): Promise<void>;
}

const GAME = { id: "game", name: "Game Studio", who: ["alex", "jamie", "avery"] };
const WRITING = { id: "writing", name: "Writing", who: ["drew"] };
const ago = (ms: number) => new Date(Date.now() - ms).toISOString();

const scenarios: Record<string, Scenario> = {
  noRooms: {
    what: "Without rooms everyone is on one open floor and nothing has walls",
    async run(w) {
      const p = await w.until("the office is drawn", () => (w.probe().zones.length ? w.probe() : undefined));
      if (!p) return;
      w.check(p.zones.length === 1 && p.zones[0]!.key === "common" && !p.zones[0]!.room, `expected only the common area, got ${p.zones.map((z) => z.key).join(", ")}`);
      w.check(p.zones[0]!.label === "COMMON AREA", `the floor's sign says "${p.zones[0]!.label}"`);
      w.check(p.zones[0]!.members.length === 10, `${p.zones[0]!.members.length} of 10 people are on the floor`);
      // Agents sit first, then freelancers.
      w.check(p.zones[0]!.members.slice(0, 3).join() === "alex,jamie,casey", `the first desks are ${p.zones[0]!.members.slice(0, 3).join()}`);
      w.check(!w.panel().includes(t("visitsTitle")), "the panel lists visits although there were none");
      w.clickDesk("sam");
      await w.until("Sam's page opens", () => document.querySelector('[data-act="back"], #panel h2'));
      w.check(w.panel().includes(t("seatNone")), "a person's page does not say that there are no rooms yet");
      w.check(!document.querySelector("select[data-seat-of]"), "a room list is offered although there are no rooms");
    },
  },
  openRoom: {
    what: "The person opens a room by name; it appears empty, with walls, and people stay where they were",
    async run(w) {
      await w.until("the office is drawn", () => w.probe().zones.length);
      w.type("roomName", "   ");
      w.click('[data-act="roomAdd"]');
      await sleep(300);
      w.check(!w.calls.length, `an empty name was sent to the app: ${w.calls.join()}`);
      w.type("roomName", "Game Studio");
      w.check(w.click('[data-act="roomAdd"]'), 'there is no "Open a room" button');
      const z = await w.until("the new room is drawn", () => w.zone("room:game-studio"));
      w.check(w.calls.join() === "addRoom:Game Studio", `the app was asked: ${w.calls.join()}`);
      w.check(z?.room && z.members.length === 0 && z.label === "GAME STUDIO", `the room is ${JSON.stringify(z)}`);
      w.check(w.zone("common")?.members.length === 10, "someone left the common area when the room opened");
      w.check(w.toast() === t("roomOpened", { name: "Game Studio" }), `the message says "${w.toast()}"`);
      w.check(w.panel().includes("Game Studio") && w.panel().includes(t("roomEmpty")), "the panel does not list the new, empty room");
      // A second room stands beside the first.
      w.type("roomName", "Writing");
      w.click('[data-act="roomAdd"]');
      const second = await w.until("the second room is drawn", () => w.zone("room:writing"));
      w.check(second && z && second.x > z.x, "the second room does not stand beside the first");
    },
  },
  seat: {
    what: "The person seats an agent and a freelancer in a room from their pages, and takes one back out",
    rooms: [{ ...GAME, who: [] }],
    async run(w) {
      await w.until("the room is drawn", () => w.zone("room:game"));
      for (const id of ["alex", "sam"]) {
        w.clickDesk(id);
        const list = await w.until(`${id}'s room list shows`, () => document.querySelector<HTMLSelectElement>(`select[data-seat-of="${id}"]`));
        if (!list) return;
        w.check([...list.options].map((o) => o.textContent).join("|") === `${t("seatCommon")}|Game Studio`, `the list offers ${[...list.options].map((o) => o.textContent).join("|")}`);
        w.check(list.value === "", `${id} is shown as already seated in "${list.value}"`);
        w.pick(`select[data-seat-of="${id}"]`, "game");
        await w.until(`${id} sits in the room`, () => w.zone("room:game")?.members.includes(id));
        w.check(!w.zone("common")?.members.includes(id), `${id} is still drawn in the common area`);
        const name = id === "alex" ? "Alex" : "Sam";
        w.check(w.toast() === t("seated", { name, room: "Game Studio" }), `the message says "${w.toast()}"`);
        await w.until(`${id}'s page shows the room`, () => document.querySelector<HTMLSelectElement>(`select[data-seat-of="${id}"]`)?.value === "game");
      }
      w.check(w.calls.join() === "seat:alex:game,seat:sam:game", `the app was asked: ${w.calls.join()}`);
      // The agent sits before the freelancer, whoever came first.
      w.check(w.zone("room:game")?.members.join() === "alex,sam", `the room seats ${w.zone("room:game")?.members.join()}`);
      w.pick('select[data-seat-of="sam"]', "");
      await w.until("Sam is back in the common area", () => w.zone("common")?.members.includes("sam"));
      w.check(w.calls.at(-1) === "seat:sam:", `the app was asked: ${w.calls.at(-1)}`);
      w.check(w.toast() === t("seatedCommon", { name: "Sam" }), `the message says "${w.toast()}"`);
      w.check(w.zone("room:game")?.members.join() === "alex", "Sam is still drawn in the room");
    },
  },
  renameRoom: {
    what: "The person renames a room; its people stay",
    rooms: [GAME],
    async run(w) {
      await w.until("the room is drawn", () => w.zone("room:game"));
      w.click('[data-act="roomEdit"][data-room="game"]');
      await w.until("the name can be edited", () => document.getElementById("roomRename"));
      w.type("roomRename", "Studio B");
      w.click('[data-act="roomSave"]');
      await w.until("the sign shows the new name", () => w.zone("room:game")?.label === "STUDIO B");
      w.check(w.calls.join() === "rename:game:Studio B", `the app was asked: ${w.calls.join()}`);
      w.check(w.zone("room:game")?.members.join() === "alex,jamie,avery", "the room lost someone when it was renamed");
      w.check(w.panel().includes("Studio B") && !w.panel().includes("Game Studio"), "the panel still shows the old name");
    },
  },
  closeRoom: {
    what: "The person closes a room after confirming; its people go back to the common area",
    rooms: [GAME, WRITING],
    async run(w) {
      await w.until("the rooms are drawn", () => w.zone("room:game") && w.zone("room:writing"));
      w.click('[data-act="roomRemove"][data-room="game"]');
      const box = await w.until("the person is asked first", () => document.querySelector(".askbox"));
      w.check(box?.textContent?.includes(t("roomCloseConfirm", { name: "Game Studio" })), `the question reads "${box?.textContent}"`);
      w.click('.askbox [data-r="0"]');
      await sleep(300);
      w.check(!w.calls.length && !!w.zone("room:game"), "the room was closed although the person said no");
      w.click('[data-act="roomRemove"][data-room="game"]');
      await w.until("the person is asked again", () => document.querySelector(".askbox"));
      w.click('.askbox [data-r="1"]');
      await w.until("the room is gone", () => !w.zone("room:game"));
      w.check(w.calls.join() === "remove:game", `the app was asked: ${w.calls.join()}`);
      w.check(["alex", "jamie", "avery"].every((id) => w.zone("common")?.members.includes(id)), "someone from the closed room is not in the common area");
      w.check(w.zone("room:writing")?.members.join() === "drew", "the other room changed");
    },
  },
  lookWalk: {
    what: "An AI looks into a closed room: its member walks there, stands on the rug, and walks back",
    rooms: [GAME, WRITING],
    history: [{ at: ago(86_400_000), from: "riley", room: "game", read: "codex:b1" }],
    async run(w) {
      await w.until("the rooms are drawn", () => w.zone("room:game") && w.probe().desks["drew"]);
      await sleep(1500);
      w.check(!w.probe().walkers.length, "an old visit from the log was played again");
      w.log({ from: "drew", fromRoom: "writing", room: "game", query: "harbor crates", found: ["claude-code:a1"], why: "The post needs the level's name." });
      const going = await w.until("Drew sets off", () => w.probe().walkers.find((x) => x.from === "drew" && x.phase === "going"));
      w.check(going?.room === "game" && !going.to, `the walk is ${JSON.stringify(going)}`);
      w.check(w.probe().away.includes("drew"), "Drew is still drawn at the desk while walking");
      const there = await w.until("Drew arrives", () => w.probe().walkers.find((x) => x.from === "drew" && x.phase === "there"), 12_000);
      const room = w.zone("room:game")!;
      w.check(there && there.x >= room.x && there.x < room.x + room.cols * 64, `Drew stands at x ${there?.x}, outside the room (${room.x} to ${room.x + room.cols * 64})`);
      // Three people in a room four desks wide: the visitor stands at the free place.
      w.check(there && there.x === room.x + 3 * 64 + 25, `Drew stands at x ${there?.x}, not on the rug`);
      w.check(there?.text === '"harbor crates"', `the words under Drew are ${there?.text}`);
      w.check(!Object.keys(w.probe().asked).length, "a look made someone work on an answer");
      await w.until("Drew walks back", () => w.probe().walkers.find((x) => x.from === "drew" && x.phase === "back"), 12_000);
      await w.until("Drew is back at the desk", () => !w.probe().walkers.length && !w.probe().away.length, 12_000);
      const panel = w.panel();
      w.check(panel.includes(t("visitsTitle")) && panel.includes("Drew") && panel.includes(t("visitSearched", { q: "harbor crates" })) && panel.includes("The post needs the level's name."), "the panel does not list the visit with what was looked for and why");
      // A conversation that belongs to nobody comes in from the lobby.
      w.log({ room: "writing", query: "blog" });
      const lost = await w.until("the unplaced visitor walks", () => w.probe().walkers.find((x) => !x.from));
      w.check(lost?.room === "writing", `the unplaced visitor goes to ${lost?.room}`);
      await w.until("the panel names them", () => w.panel().includes(t("visitStranger")));
    },
  },
  askAsleep: {
    what: "An AI asks a colleague who was resting: they get up and work on it, the answer shows, the visitor walks back",
    rooms: [GAME, WRITING],
    async run(w) {
      await w.until("the rooms are drawn", () => w.zone("room:game") && w.probe().desks["sam"]);
      await w.until("Sam rests in the break room", () => w.probe().resting.includes("sam"));
      w.log({ id: "q1", from: "drew", fromRoom: "writing", to: "sam", ask: "Which languages does the app speak?", why: "For the blog post." });
      const going = await w.until("Drew sets off to Sam", () => w.probe().walkers.find((x) => x.to === "sam" && x.phase === "going"));
      w.check(going?.from === "drew", `the walk is ${JSON.stringify(going)}`);
      w.check(!Object.keys(w.probe().asked).length, "Sam is at work before Drew has arrived");
      const there = await w.until("Drew stands at Sam's desk", () => w.probe().walkers.find((x) => x.to === "sam" && x.phase === "there"), 12_000);
      const desk = w.probe().desks["sam"]!;
      w.check(there?.x === desk[0] + 42 && there.y === desk[1] + 5, `Drew stands at ${there?.x},${there?.y}; Sam's desk is at ${desk}`);
      w.check(w.probe().asked["sam"] === "working", `Sam is ${w.probe().asked["sam"] ?? "not shown at work"}`);
      w.check(!w.probe().resting.includes("sam"), "Sam is still drawn asleep in the break room");
      w.check(there?.text === "Which languages does the app speak?" && !there.answered, `under the desk: ${JSON.stringify(there)}`);
      const row = () => document.querySelector('li.asked[data-ask="q1"]')?.textContent ?? "";
      w.check(row().includes(t("askWaiting")) && row().includes("Sam") && row().includes("Drew") && row().includes("For the blog post."), `the panel row reads "${row()}"`);
      // Waiting takes as long as it takes.
      await sleep(9000);
      w.check(w.probe().walkers.some((x) => x.to === "sam" && x.phase === "there"), "Drew left before the answer came");
      w.log({ id: "q1", from: "drew", fromRoom: "writing", to: "sam", ask: "Which languages does the app speak?", answer: "Turkish and English, see [claude-code:c1].", found: ["claude-code:c1"] });
      const answered = await w.until("the answer shows", () => w.probe().walkers.find((x) => x.to === "sam" && x.answered));
      w.check(answered?.text === "Turkish and English, see [claude-code:c1]." && answered.phase === "there", `after the answer: ${JSON.stringify(answered)}`);
      w.check(w.probe().asked["sam"] === "done", `Sam is ${w.probe().asked["sam"]} after answering`);
      w.check(document.querySelectorAll("li.asked").length === 1, `the question takes ${document.querySelectorAll("li.asked").length} rows in the panel`);
      w.check(row().includes(t("askAnswered", { a: "Turkish and English, see [claude-code:c1]." })) && !row().includes(t("askWaiting")), `the panel row reads "${row()}"`);
      await w.until("Drew walks back", () => w.probe().walkers.find((x) => x.to === "sam" && x.phase === "back"), 12_000);
      w.check(!w.probe().asked["sam"], "Sam still works on the question after Drew left");
      await w.until("everyone is back where they were", () => !w.probe().walkers.length && !w.probe().away.length && w.probe().resting.includes("sam"), 12_000);
    },
  },
  askIntoRoom: {
    what: "An AI in the common area asks someone in a room, who could not answer; the person sees why",
    rooms: [GAME],
    async run(w) {
      await w.until("the room is drawn", () => w.zone("room:game") && w.probe().desks["riley"]);
      w.log({ id: "q2", from: "riley", room: "game", to: "jamie", ask: "How many crates are there?" });
      const there = await w.until("Riley stands at Jamie's desk", () => w.probe().walkers.find((x) => x.to === "jamie" && x.phase === "there"), 12_000);
      const desk = w.probe().desks["jamie"]!;
      const room = w.zone("room:game")!;
      w.check(there?.x === desk[0] + 42 && there.x >= room.x && there.x < room.x + room.cols * 64, `Riley stands at x ${there?.x}`);
      w.check(w.probe().asked["jamie"] === "working", `Jamie is ${w.probe().asked["jamie"]}`);
      w.log({ id: "q2", from: "riley", room: "game", to: "jamie", ask: "How many crates are there?", failed: "codex did not answer within 240 s" });
      const ended = await w.until("the failure shows", () => w.probe().walkers.find((x) => x.to === "jamie" && x.answered));
      w.check(ended?.text === t("askFailedShort"), `under the desk: "${ended?.text}"`);
      const row = document.querySelector('li.asked[data-ask="q2"]')?.textContent ?? "";
      w.check(row.includes(t("askFailed", { why: "codex did not answer within 240 s" })), `the panel row reads "${row}"`);
      await w.until("Riley is back at the desk", () => !w.probe().walkers.length && !w.probe().away.length, 16_000);
    },
  },
  askUnderWay: {
    what: "The window opens while a question is still being answered: it shows, and finished ones are not replayed",
    rooms: [GAME],
    history: [
      { at: ago(3_600_000), id: "old", from: "riley", room: "game", to: "alex", ask: "An old question?" },
      { at: ago(3_590_000), id: "old", from: "riley", room: "game", to: "alex", ask: "An old question?", answer: "An old answer." },
      { at: ago(20_000), id: "now", from: "casey", room: "game", to: "avery", ask: "Is the regression run green?" },
    ],
    async run(w) {
      const there = await w.until("Casey stands at Avery's desk", () => w.probe().walkers.find((x) => x.to === "avery" && x.phase === "there"), 12_000);
      w.check(there?.from === "casey", `the walk is ${JSON.stringify(there)}`);
      w.check(!w.probe().walkers.some((x) => x.to === "alex"), "a question answered an hour ago was played again");
      const rows = [...document.querySelectorAll("li.asked")].map((x) => x.textContent ?? "");
      w.check(rows.length === 2, `the panel shows ${rows.length} questions`);
      w.check(rows[0]?.includes(t("askWaiting")) && rows[1]?.includes(t("askAnswered", { a: "An old answer." })), `the panel rows read ${JSON.stringify(rows)}`);
      w.log({ id: "now", from: "casey", room: "game", to: "avery", ask: "Is the regression run green?", answer: "Yes, all green." });
      await w.until("the answer shows", () => w.probe().walkers.find((x) => x.to === "avery" && x.answered && x.text === "Yes, all green."));
    },
  },
};

async function run(name: string, sc: Scenario) {
  const problems: string[] = [];
  const log: string[] = [];
  const t0 = performance.now();
  const note = (line: string) => void log.push(`${((performance.now() - t0) / 1000).toFixed(1).padStart(5)}s ${line}`);

  // ---- the stand-in for the app ----
  const base = demoApi();
  const view = (await base.get()) as View;
  view.lang = "en";
  view.rooms = (sc.rooms ?? []).map((r) => ({ id: r.id, name: r.name }));
  view.visits = [...(sc.history ?? [])];
  const members = view.office!.members as unknown as { id: string; room?: string }[];
  for (const r of sc.rooms ?? []) for (const id of r.who) members.find((m) => m.id === id)!.room = r.id;
  const calls: string[] = [];
  let push: (v: View) => void = () => undefined;
  const send = () => push(structuredClone(view));
  const did = <T,>(what: string, change: () => T) => async (): Promise<T> => {
    calls.push(what);
    note(`the app is asked: ${what}`);
    const r = change();
    send();
    // The app answers in JSON, which has no "undefined": a command with nothing to say answers null.
    return (r ?? null) as T;
  };
  const api: Api = {
    ...base,
    get: async () => structuredClone(view),
    onUpdate: (fn) => void (push = fn),
    addRoom: (n) => did(`addRoom:${n}`, () => {
      const id = n.toLowerCase().replace(/[^a-z0-9]+/g, "-");
      view.rooms!.push({ id, name: n });
      return { roomId: id };
    })(),
    renameRoom: (id, n) => did(`rename:${id}:${n}`, () => void (view.rooms!.find((r) => r.id === id)!.name = n))(),
    removeRoom: (id) => did(`remove:${id}`, () => {
      view.rooms = view.rooms!.filter((r) => r.id !== id);
      for (const m of members) if (m.room === id) delete m.room;
    })(),
    seatMember: (id, room) => did(`seat:${id}:${room ?? ""}`, () => {
      const m = members.find((x) => x.id === id)!;
      if (room) m.room = room;
      else delete m.room;
    })(),
    roomNotes: (id) => did(`notes:${id}`, () => undefined)(),
  };
  (window as unknown as { crewroom: Api }).crewroom = api;
  // A headless browser whose clock runs fast paints only now and then. The scene is drawn on the same fast
  // clock as everything else here, so a walk takes the frames it would take on a screen.
  window.requestAnimationFrame = (fn) => window.setTimeout(() => fn(performance.now()), 16);
  await import("../src/app.js");

  const canvas = document.getElementById("office") as HTMLCanvasElement;
  let stamp = 0;
  const world: World = {
    calls,
    log(v) {
      // Each line is later than the last one, as in the file.
      stamp = Math.max(stamp + 1, Date.now());
      view.visits!.push({ ...v, at: new Date(stamp).toISOString() });
      note(`the log gets: ${JSON.stringify(v)}`);
      send();
    },
    probe: sceneProbe,
    async until(what, fn, ms = 8000) {
      const end = performance.now() + ms;
      for (;;) {
        const v = fn();
        if (v) {
          note(`ok: ${what}`);
          return v;
        }
        if (performance.now() >= end) break;
        await sleep(40);
      }
      problems.push(`never happened: ${what}`);
      note(`NEVER: ${what} | walkers ${JSON.stringify(sceneProbe().walkers)} | asked ${JSON.stringify(sceneProbe().asked)}`);
      return undefined;
    },
    check(ok, problem) {
      if (!ok) {
        problems.push(problem);
        note(`WRONG: ${problem}`);
      }
    },
    note,
    click(sel) {
      const el = document.querySelector<HTMLElement>(sel);
      el?.click();
      return !!el;
    },
    clickDesk(id) {
      const p = sceneProbe();
      const at = p.desks[id];
      if (!at) return void problems.push(`${id} has no desk to click`);
      const r = canvas.getBoundingClientRect();
      // Scene pixels to window pixels: the scene is drawn `ps` canvas pixels to one of its own.
      const ps = Math.ceil(canvas.width / p.w);
      const k = (ps * r.width) / canvas.width;
      canvas.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: r.left + (at[0] + 32) * k, clientY: r.top + (at[1] + 30) * k }));
    },
    type(id, text) {
      const el = document.getElementById(id) as HTMLInputElement | null;
      if (!el) return void problems.push(`there is no field "${id}" to type in`);
      el.value = text;
      el.dispatchEvent(new Event("input", { bubbles: true }));
    },
    pick(sel, value) {
      const el = document.querySelector<HTMLSelectElement>(sel);
      if (!el) return void problems.push(`there is no list ${sel} to pick from`);
      el.value = value;
      el.dispatchEvent(new Event("change", { bubbles: true }));
    },
    panel: () => document.getElementById("panel")?.textContent ?? "",
    toast: () => {
      const el = document.getElementById("toast");
      return el && !el.hidden ? (el.textContent ?? "") : "";
    },
    zone: (key) => sceneProbe().zones.find((z) => z.key === key),
  };
  await sc.run(world);
  return { name, what: sc.what, ok: problems.length === 0, problems, log };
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
