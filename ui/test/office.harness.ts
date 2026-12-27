// Scenarios for rooms, visits and questions in the office: the real window (app.ts and the real scene)
// against a stand-in for the app behind it. The person's part is done as a person does it: typing a
// room's name, pressing the buttons, clicking a desk, picking a room from the list. What the AI tools'
// helper would write to the visit log is handed to the window the way the app hands it over. Each
// scenario is one page load (`?s=name`); `run.mjs` loads them all in a headless browser.
import { editFloor } from "../src/office.js";
import { edges } from "../src/floor/map.js";
import { placeDesks } from "../src/floor/plan.js";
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
  /** Picks a desk up and lets it go this many scene pixels away. */
  dragDesk(id: string, dx: number, dy: number): void;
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
  /** A second, closed office "Studio" is already there. */
  two?: boolean;
  /** Lines already in the visit log when the window starts. */
  history?: Visit[];
  run(w: World): Promise<void>;
}

const GAME = { id: "game", name: "Game Studio", who: ["alex", "jamie", "avery"] };
const WRITING = { id: "writing", name: "Writing", who: ["drew"] };
const ago = (ms: number) => new Date(Date.now() - ms).toISOString();

const tabs = () => [...document.querySelectorAll<HTMLElement>("#offices [data-office]")].map((b) => `${b.dataset.office}${b.classList.contains("on") ? "*" : ""}`).join();
const confirm = () => document.querySelector<HTMLElement>('.askbox [data-r="1"]')?.click();

const scenarios: Record<string, Scenario> = {
  officeHire: {
    what: "A person is added by hand with a name, a role and a folder; a nameless one is not",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      w.click('details[data-fold="hire"] summary');
      w.click('[data-act="hire"]');
      await sleep(200);
      w.check(!w.calls.length, `a person without a name was sent: ${w.calls.join()}`);
      w.type("hireName", "Nil");
      w.type("hireRole", "Writer");
      w.type("hireFolder", "D:\\docs");
      w.click('[data-act="hire"]');
      await w.until("Nil has a desk", () => w.probe().desks["nil"]);
      w.check(w.calls.join() === "addMember:Nil:Writer:D:\\docs", `the app was asked: ${w.calls.join()}`);
      w.check((document.getElementById("hireName") as HTMLInputElement).value === "", "the name stayed in the field");
    },
  },
  officeHireRules: {
    what: "Someone added by hand has nothing to read rules from: the person writes them; someone with conversations keeps the other way",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      w.click('details[data-fold="hire"] summary');
      w.type("hireName", "Nil");
      w.type("hireRole", "Writer");
      w.click('[data-act="hire"]');
      await w.until("Nil has a desk", () => w.probe().desks["nil"]);
      w.clickDesk("nil");
      await w.until("Nil's rules can be written by hand", () => document.querySelector('[data-act="rulesWrite"]'));
      w.check(!document.querySelector('[data-act="rulesDraft"]'), "Nil is offered rules read from conversations there are none of");
      w.click('[data-act="rulesWrite"]');
      await w.until("an empty page for the rules", () => (document.getElementById("rRules") as HTMLTextAreaElement | null)?.value === "");
      w.type("rRules", "- Etsy listings only.\nAsk before changing a price.");
      w.pick("#rTool", "claude");
      w.click('[data-act="rulesSave"]');
      await w.until("the rules are sent", () => w.calls.at(-1)?.startsWith("rulesSave:"));
      w.check(w.calls.at(-1) === "rulesSave:nil:claude:Etsy listings only.|Ask before changing a price.", `the app was asked: ${w.calls.join()}`);
      w.clickDesk("sam");
      await w.until("Sam can be made an agent from the conversations", () => document.querySelector('[data-act="rulesDraft"]'));
      w.check(!document.querySelector('[data-act="rulesWrite"]'), "someone with conversations is offered an empty page");
    },
  },
  officeAdd: {
    what: "With one office there is only a button to open another; a named office appears as a tab and can be switched back and forth",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      w.check(tabs() === "", `one office shows tabs: ${tabs()}`);
      w.check(w.click("[data-office-new]"), "there is no button for a new office");
      await w.until("a name is asked", () => document.getElementById("askText"));
      confirm();
      await sleep(200);
      w.check(!w.calls.length, `an office without a name was asked for: ${w.calls.join()}`);
      w.click("[data-office-new]");
      w.type("askText", "Web Studio");
      confirm();
      await w.until("the new office is the open tab", () => tabs() === "main,web-studio*");
      w.check(w.calls.join() === "addOffice:Web Studio", `the app was asked: ${w.calls.join()}`);
      await w.until("the new office's name hangs on its wall", () => w.probe().pieces["company"]);
      w.click('#offices [data-office="main"]');
      await w.until("the first office is open again", () => tabs() === "main*,web-studio");
      w.check(w.calls.at(-1) === "switchOffice:main", `the app was asked: ${w.calls.join()}`);
      await w.until("the first office, with no company name set, has a bare wall again", () => !w.probe().pieces["company"]);
    },
  },
  officeMove: {
    what: "A person moves to another office from their page, or along with a new one",
    two: true,
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      w.clickDesk("sam");
      await w.until("Sam's page offers the other office", () => document.querySelector('select[data-move-of="sam"]'));
      w.pick('select[data-move-of="sam"]', "studio");
      await w.until("Sam leaves", () => !w.probe().desks["sam"]);
      w.check(w.calls.join() === "moveMember:sam:studio", `the app was asked: ${w.calls.join()}`);
      w.click("[data-office-new]");
      w.type("askText", "Web");
      w.check(w.click('.askbox [data-pick="alex"]'), "the new office does not offer to take people along");
      confirm();
      await w.until("Alex moves along", () => w.calls.join().endsWith("addOffice:Web,moveMember:alex:web"));
    },
  },
  officeMoveAsks: {
    what: "Moving someone out of a locked room, or into an office others can see, is asked first",
    two: true,
    rooms: [{ id: "game", name: "Game Studio", who: ["sam"] }],
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      w.click('details[data-fold="rooms"] summary');
      w.click('[data-act="roomLock"][data-room="game"]');
      await w.until("the room is locked", () => w.calls.includes("lock:game:true"));
      await sleep(300);
      w.clickDesk("sam");
      await w.until("Sam's page offers the other office", () => document.querySelector('select[data-move-of="sam"]'));
      w.pick('select[data-move-of="sam"]', "studio");
      await w.until("it is asked first", () => document.querySelector(".askbox"));
      document.querySelector<HTMLElement>('.askbox [data-r="0"]')!.click();
      await sleep(200);
      w.check(!w.calls.some((c) => c.startsWith("moveMember")), `they were moved after a no: ${w.calls.join()}`);
      w.pick('select[data-move-of="sam"]', "studio");
      await w.until("it is asked again", () => document.querySelector(".askbox"));
      confirm();
      await w.until("they move after a yes", () => w.calls.at(-1) === "moveMember:sam:studio");
    },
  },
  officeBuild: {
    what: "An office is built from chosen folders, after saying who loses how many conversations",
    two: true,
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      w.click('details[data-fold="hire"] summary');
      w.check(w.click('[data-act="build"]'), "there is no way to build from history");
      await w.until("the folders are offered", () => document.querySelector(".askbox [data-pick]"));
      document.querySelector<HTMLElement>(".askbox [data-pick]")!.click();
      confirm();
      await w.until("what would be taken is said", () => document.querySelector(".askbox p")?.textContent?.includes("Sam 2"));
      w.check(!w.calls.some((c) => c.startsWith("build:")), "it was built without asking");
      confirm();
      await w.until("it is built", () => w.calls.at(-1) === "build:D:\\game");
    },
  },
  officeVisits: {
    what: "A look from another office says who came and from where",
    history: [{ at: "2026-12-27T10:00:00Z", from: "nil", fromName: "Nil", fromOffice: "Studio", room: "", query: "launch", found: ["a"] }],
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      const row = () => document.querySelector('details[data-fold="visits"] li')?.textContent ?? "";
      await w.until("the look is listed with its visitor", () => row().includes("Nil (Studio)") && row().includes("Common area"));
    },
  },
  officePan: {
    what: "An office wider than the window is moved by dragging its floor or turning the wheel",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      const wrap = document.getElementById("officeWrap")!;
      const canvas = document.getElementById("office")!;
      // A hand-drawn office keeps its size when the window gets narrower.
      w.click('[data-edit="start"]');
      await sleep(800);
      w.click('[data-edit="save"]');
      await w.until("the drawn office is saved", () => w.calls.some((c) => c.startsWith("floor:")));
      await sleep(600);
      // Narrower than the narrowest scene, and tall enough that nothing scrolls down.
      wrap.style.cssText = "max-width: 500px; align-self: flex-start; height: 1100px";
      window.dispatchEvent(new Event("resize"));
      if (!(await w.until("the scene is wider than its window", () => wrap.scrollWidth > wrap.clientWidth + 40))) return;
      wrap.scrollLeft = 0;
      const r = wrap.getBoundingClientRect();
      const at = (x: number) => ({ bubbles: true, button: 0, pointerId: 1, clientX: r.left + x, clientY: r.bottom - 6 });
      canvas.dispatchEvent(new PointerEvent("pointerdown", at(200)));
      canvas.dispatchEvent(new PointerEvent("pointermove", at(150)));
      canvas.dispatchEvent(new PointerEvent("pointerup", at(150)));
      w.check(Math.round(wrap.scrollLeft) === 50, `dragging the floor moved it to ${wrap.scrollLeft}`);
      if (wrap.scrollHeight <= wrap.clientHeight + 1) {
        canvas.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: 30 }));
        w.check(Math.round(wrap.scrollLeft) === 80, `the wheel moved it to ${wrap.scrollLeft}`);
      } else w.check(false, `scrolls down too: ${wrap.scrollHeight} in ${wrap.clientHeight}, canvas ${canvas.style.height} ${canvas.style.width}, dpr ${devicePixelRatio}`);
    },
  },
  officeMenu: {
    what: "The open office can be renamed, opened to the others and deleted; the first one cannot be deleted",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      w.click("[data-office-menu]");
      w.check(!document.querySelector("[data-office-menu]") || !document.querySelector('[data-om="remove"]'), "a single office offers a menu to delete it");
      w.click("[data-office-new]");
      w.type("askText", "Studio");
      confirm();
      await w.until("the new office is open", () => tabs() === "main,studio*");
      w.click("[data-office-menu]");
      w.check(w.click('[data-om="open"]'), "there is no way to open the office to the others");
      await w.until("it is opened", () => w.calls.at(-1) === "openOffice:studio:true");
      w.click("[data-office-menu]");
      w.click('[data-om="rename"]');
      w.type("askText", "Atelier");
      confirm();
      await w.until("the tab has the new name", () => document.querySelector('#offices [data-office="studio"]')?.textContent?.includes("Atelier"));
      w.click("[data-office-menu]");
      w.click('[data-om="remove"]');
      await sleep(150);
      w.check(!w.calls.some((c) => c.startsWith("removeOffice")), "the office was deleted without asking");
      confirm();
      await w.until("only the first office is left", () => tabs() === "" && w.calls.at(-1) === "removeOffice:studio");
    },
  },
  editEdges: {
    what: "Pulling a border of an area makes it smaller or bigger, and Undo puts it back",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      const canvas = document.getElementById("office") as HTMLCanvasElement;
      const at = (x: number, y: number) => {
        const r = canvas.getBoundingClientRect();
        const k = (Math.ceil(canvas.width / w.probe().w) * r.width) / canvas.width;
        return { bubbles: true, cancelable: true, button: 0, pointerId: 1, clientX: r.left + x * k, clientY: r.top + y * k };
      };
      const pull = async (x0: number, y0: number, x1: number, y1: number) => {
        canvas.dispatchEvent(new PointerEvent("pointerdown", at(x0, y0)));
        canvas.dispatchEvent(new PointerEvent("pointermove", at(x1, y1)));
        canvas.dispatchEvent(new PointerEvent("pointerup", at(x1, y1)));
        await sleep(600);
      };
      w.click('[data-edit="start"]');
      await sleep(800);
      const cells = () => editFloor()!.map!.cells.join("/");
      const count = (ch: string) => [...cells()].filter((c) => c === ch).length;
      const was = cells(), common = count("-"), brk = count("*");
      // The break room's left border: pull it right, so the break room gets smaller.
      const edge = edges(editFloor()!.map!).find((e) => e.axis === "x" && e.before === "-" && e.after === "*")!;
      const x = edge.line * 16, y = 34 + edge.from * 16 + 40;
      await pull(x, y, x + 48, y);
      w.check(count("*") < brk && count("-") > common, "the break room did not get smaller");
      // The bottom of the building: pull it up.
      const low = edges(editFloor()!.map!).find((e) => e.axis === "y" && e.before === "-" && e.after === ".")!;
      const before = count("-");
      await pull(low.from * 16 + 40, 34 + low.line * 16, low.from * 16 + 40, 34 + low.line * 16 - 64);
      w.check(count("-") < before, "the open floor did not get smaller");
      w.click('[data-edit="undo"]');
      w.click('[data-edit="undo"]');
      await sleep(400);
      w.check(cells() === was, "Undo did not put the borders back");
    },
  },
  editKeeps: {
    what: "With a room and saved desk places, starting to edit moves nothing, and Cancel undoes a seat change",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      w.dragDesk("sam", 0, 232);
      await sleep(400);
      w.click('details[data-fold="rooms"] summary');
      w.type("roomName", "Studio");
      w.click('[data-act="roomAdd"]');
      await w.until("the room is drawn", () => w.zone("room:studio"));
      await sleep(600);
      const before = JSON.stringify(w.probe().desks);
      w.click('[data-edit="start"]');
      await sleep(800);
      w.check(JSON.stringify(w.probe().desks) === before, `desks moved when editing began: ${before} became ${JSON.stringify(w.probe().desks)}`);
      const [x, y] = w.probe().desks["sam"]!;
      w.dragDesk("sam", 8 - x, 34 + 32 - y);
      await w.until("Sam is seated in the room", () => w.calls.includes("seat:sam:studio"));
      await sleep(400);
      w.click('[data-edit="cancel"]');
      await w.until("Cancel takes Sam out again", () => w.calls.includes("seat:sam:"));
    },
  },
  editOffice: {
    what: "Editing starts from what is on screen, draws rooms and shapes, saves them, and a desk dragged into a room seats its owner",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      const canvas = document.getElementById("office") as HTMLCanvasElement;
      const at = (x: number, y: number) => {
        const r = canvas.getBoundingClientRect();
        const k = (Math.ceil(canvas.width / w.probe().w) * r.width) / canvas.width;
        return { bubbles: true, cancelable: true, button: 0, pointerId: 1, clientX: r.left + x * k, clientY: r.top + y * k };
      };
      const stroke = async (x0: number, y0: number, x1: number, y1: number) => {
        canvas.dispatchEvent(new PointerEvent("pointerdown", at(x0, y0)));
        canvas.dispatchEvent(new PointerEvent("pointermove", at(x1, y1)));
        canvas.dispatchEvent(new PointerEvent("pointerup", at(x1, y1)));
        await sleep(600);
      };
      const before = JSON.stringify(w.probe().desks);
      w.check(w.click('[data-edit="start"]'), "there is no button to edit the office");
      await sleep(800);
      w.check(JSON.stringify(w.probe().desks) === before, `desks moved when editing began: ${before} became ${JSON.stringify(w.probe().desks)}`);
      // A room drawn under the last row.
      w.click('[data-edit="tool:paint"]');
      w.type("editRoomName", "Studio");
      w.click('[data-edit="room"]');
      await w.until("the room can be picked", () => (document.getElementById("editArea") as HTMLSelectElement | null)?.value === "room:studio");
      const low = Math.max(...Object.values(w.probe().desks).map((d) => d[1])) + 80;
      const top = Math.ceil((low - 34) / 16) * 16 + 34;
      await stroke(2, top + 2, 190, top + 110);
      w.check(!!w.zone("room:studio"), "the drawn room is not there");
      w.click('[data-edit="tool:door"]');
      await stroke(40, top + 1, 40, top + 1);
      w.click('[data-edit="tool:add"]');
      await stroke(250, top + 40, 250, top + 40);
      w.click('[data-edit="tool:style"]');
      w.pick("#editFloorStyle", "ceramic");
      await stroke(100, top + 60, 100, top + 60);
      w.click('[data-edit="tool:move"]');
      const [x, y] = w.probe().desks["sam"]!;
      await stroke(x + 32, y + 30, 70 + 32, top + 16 + 30);
      await w.until("Sam is seated in the drawn room", () => w.calls.includes("seat:sam:studio"));
      await w.until("Sam's desk is in the room", () => w.zone("room:studio")?.members.includes("sam") && w.probe().desks["sam"]![1] >= top);
      w.check(!w.calls.some((c) => c.startsWith("floor:")), "the plan was saved before Save");
      w.check(w.click('[data-edit="save"]'), "there is no Save");
      await w.until("the plan is saved", () => w.calls.some((c) => c.startsWith("floor:")));
      await sleep(600);
      w.check(w.zone("room:studio")?.members.join() === "sam" && w.probe().desks["sam"]![1] >= top, "the saved office is not the one that was drawn");
    },
  },
  moveThings: {
    what: "A plant and the clock can be dragged, and a desk turned with a right click",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().pieces["plant:0"] && w.probe().desks["sam"]))) return;
      const canvas = document.getElementById("office") as HTMLCanvasElement;
      const k = () => (Math.ceil(canvas.width / w.probe().w) * canvas.getBoundingClientRect().width) / canvas.width;
      const fire = (type: string, x: number, y: number, button = 0) => {
        const r = canvas.getBoundingClientRect();
        canvas.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, button, pointerId: 1, clientX: r.left + x * k(), clientY: r.top + y * k() }));
      };
      const move = async (key: string, dx: number, dy: number, expect: [number, number]) => {
        const [x, y] = w.probe().pieces[key]!;
        fire("pointerdown", x! + 3, y! + 3);
        fire("pointermove", x! + 3 + dx, y! + 3 + dy);
        fire("pointerup", x! + 3 + dx, y! + 3 + dy);
        await w.until(`${key} moves`, () => w.probe().pieces[key]![0] === x! + expect[0] && w.probe().pieces[key]![1] === y! + expect[1]);
      };
      await move("plant:0", -40, -40, [-40, -40]);
      // Wall pieces stay on the wall, however far down they are pulled.
      await move("clock", -20, 200, [-20, 34 - 7 - 8]);
      const [x, y] = w.probe().desks["sam"]!;
      const asked = w.calls.length;
      fire("contextmenu", x + 32, y + 30, 2);
      await w.until("the turned desk is saved", () => w.calls.slice(asked).some((c) => c.startsWith("floor:")));
      w.check(w.probe().desks["sam"]!.join() === `${x},${y}`, "turning the desk moved it");
    },
  },
  deskPlaces: {
    what: "Saved desk places never put one desk on another",
    async run(w) {
      const two = placeDesks(["a", "b", "c"], 3, 300, { a: { x: 64, y: 0 }, b: { x: 70, y: 8 } });
      w.check(two.map((s) => `${s.x},${s.y}`).join(" ") === "64,0 0,0 128,0", `overlapping places give ${JSON.stringify(two)}`);
      const corner = placeDesks(["a", "b"], 4, 300, { a: { x: 0, y: 0 } }, [{ x: 0, y: 0 }, { x: 64, y: 0 }]);
      w.check(corner.map((s) => `${s.x},${s.y}`).join(" ") === "128,0 192,0", `beside the manager's corner: ${JSON.stringify(corner)}`);
    },
  },
  moveDesk: {
    what: "A desk dragged on the open floor stays where it is let go, and the others stay put",
    async run(w) {
      if (!(await w.until("the office is drawn", () => w.probe().desks["sam"]))) return;
      const before = { ...w.probe().desks };
      const low = Math.max(...Object.values(before).map((d) => d[1]));
      const [x, y] = before["sam"]!;
      const down = Math.ceil((low + 80 - y) / 8) * 8;
      w.dragDesk("sam", 0, down);
      await w.until("Sam's desk moves down", () => w.probe().desks["sam"]![1] === y + down);
      w.check(w.probe().desks["sam"]![0] === x, "the desk moved sideways");
      w.check(Object.keys(before).every((id) => id === "sam" || w.probe().desks[id]!.join() === before[id]!.join()), "another desk moved on its own");
      w.check(w.calls.some((c) => c.startsWith("floor:")), "the new place was not saved");
      const [ax, ay] = w.probe().desks["alex"]!, [jx, jy] = w.probe().desks["jamie"]!;
      w.dragDesk("alex", jx - ax, jy - ay);
      await w.until("Alex and Jamie change places", () => w.probe().desks["alex"]!.join() === `${jx},${jy}` && w.probe().desks["jamie"]!.join() === `${ax},${ay}`);
    },
  },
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
      w.check(["alex", "jamie", "avery"].every((id) => w.zone("common")?.members.includes(id)), "someone from the removed room is not in the common area");
      w.check(w.zone("room:writing")?.members.join() === "drew", "the other room changed");
    },
  },
  lookWalk: {
    what: "An AI looks into another room: its member walks there, stands on the rug, and walks back",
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
  if (sc.two) view.offices = [{ id: "main", name: "", open: false, current: true, waiting: 0, working: 0 }, { id: "studio", name: "Studio", open: false, current: false, waiting: 0, working: 0 }];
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
    lockRoom: (id, on) => did(`lock:${id}:${on}`, () => void Object.assign(view.rooms!.find((r) => r.id === id)!, { locked: on }))(),
    seatMember: (id, room) => did(`seat:${id}:${room ?? ""}`, () => {
      const m = members.find((x) => x.id === id)!;
      if (room) m.room = room;
      else delete m.room;
    })(),
    saveFloor: (floor) => did(`floor:${floor ? Object.keys(floor.desks).length : "none"}`, () => {
      if (floor) view.floor = floor;
      else delete view.floor;
    })(),
    roomNotes: (id) => did(`notes:${id}`, () => undefined)(),
    addMember: (name, role, folder) => did(`addMember:${name}:${role}:${folder ?? ""}`, () => {
      const id = name.toLowerCase();
      members.push({ ...structuredClone(members.find((m) => m.id === "sam")!), id, name, role, sessions: [] } as never);
      return { id };
    })(),
    moveMember: (id, office) => did(`moveMember:${id}:${office}`, () => void members.splice(members.findIndex((m) => m.id === id), 1))(),
    rulesSave: (id, draft) => did(`rulesSave:${id}:${draft.tool}:${draft.rules.join("|")}`, () => undefined)(),
    previewBuild: (folders) => did(`preview:${folders.join()}`, () => ({ folders: [["D:\\game", 3]], losing: folders.length ? [["Sam", 2]] : [], sessions: folders.length ? ["a", "b", "c"] : [] }))(),
    buildOffice: (folders) => did(`build:${folders.join()}`, () => undefined)(),
    addOffice: (name) => did(`addOffice:${name}`, () => {
      const id = name.toLowerCase().replace(/[^a-z0-9]+/g, "-");
      view.offices ??= [{ id: "main", name: "", open: false, current: true, waiting: 0, working: 0 }];
      view.offices.forEach((o) => (o.current = false));
      view.offices.push({ id, name, open: false, current: true, waiting: 0, working: 0 });
      return { officeId: id };
    })(),
    switchOffice: (id) => did(`switchOffice:${id}`, () => void view.offices!.forEach((o) => (o.current = o.id === id)))(),
    renameOffice: (id, name) => did(`renameOffice:${id}:${name}`, () => void (view.offices!.find((o) => o.id === id)!.name = name))(),
    openOffice: (id, open) => did(`openOffice:${id}:${open}`, () => void (view.offices!.find((o) => o.id === id)!.open = open))(),
    removeOffice: (id) => did(`removeOffice:${id}`, () => {
      view.offices = view.offices!.filter((o) => o.id !== id);
      view.offices[0]!.current = true;
    })(),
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
    dragDesk(id, dx, dy) {
      const p = sceneProbe();
      const at = p.desks[id];
      if (!at) return void problems.push(`${id} has no desk to drag`);
      const r = canvas.getBoundingClientRect();
      const k = (Math.ceil(canvas.width / p.w) * r.width) / canvas.width;
      const fire = (type: string, x: number, y: number) => canvas.dispatchEvent(new PointerEvent(type, { bubbles: true, button: 0, pointerId: 1, clientX: r.left + x * k, clientY: r.top + y * k }));
      fire("pointerdown", at[0] + 32, at[1] + 30);
      fire("pointermove", at[0] + 32 + dx, at[1] + 30 + dy);
      fire("pointerup", at[0] + 32 + dx, at[1] + 30 + dy);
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
