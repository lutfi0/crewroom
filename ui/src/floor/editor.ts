/** Edit mode: the toolbar over the office, and what the pointer does with each tool. */
import { t } from "../i18n.js";
import { editFloor, editStart, editStop, FLOORS, grown, noSpace, pieceAt, setPreview, showHandles, WALLS, type RoomInfo } from "../office.js";
import { type Floor } from "./plan.js";
import { BREAK, COMMON, type Edge, edgeAt, type FloorMap, moveEdge, OUT, paint, roomChar, T, toggleDoor } from "./map.js";

export interface EditorHost {
  wrap: HTMLElement;
  rooms(): RoomInfo[];
  /** Opens a room with this name and gives its id. */
  addRoom(name: string): Promise<string | undefined>;
  save(floor: Floor | null): void;
  /** The plan changed size or left edit mode: lay the canvas out again. */
  refresh(): void;
  ask(message: string, ok: string): Promise<boolean>;
  /** Who sits where, and moving someone back without asking again. */
  seats(): Record<string, string | undefined>;
  seat(id: string, room: string | undefined): void;
}

/** A member moved to another room by dragging the desk. */
export interface Seated { id: string; from?: string; to?: string }

const esc = (s: string) => s.replace(/[&<>"']/g, (ch) => `&#${ch.charCodeAt(0)};`);
type Tool = "move" | "paint" | "door" | "style" | "add" | "delete";
const KINDS = ["plant", "couch", "rug", "shelf", "table", "meeting", "board"] as const;
const WINDOWS = ["", "wide", "glass", "none"] as const;

export function createEditor(host: EditorHost) {
  const bar = document.createElement("div");
  bar.id = "editBar";
  host.wrap.prepend(bar);
  let on = false;
  let tool: Tool = "move";
  let area = COMMON;
  let floorStyle = "", wallStyle = "", kind: string = KINDS[0];
  let history: { floor: Floor; seat?: Seated }[] = [];
  let from: [number, number] | undefined;
  /** The border being pulled, and the floor as it was before. */
  let pull: { edge: Edge; floor: Floor } | undefined;

  const map = () => editFloor()!.map!;
  /** Takes a changed floor into the draft, remembering the one before for Undo. */
  function change(next: Floor, before = editFloor()!, seat?: Seated): void {
    history.push({ floor: before, seat });
    editFloor(next);
    host.refresh();
    render();
  }
  const changeMap = (m: FloorMap) => {
    if (m !== map()) change({ ...editFloor()!, map: m });
  };

  const opt = (value: string, label: string, chosen: string) => `<option value="${value}" ${value === chosen ? "selected" : ""}>${esc(label)}</option>`;
  const button = (act: string, label: string, pressed = false) => `<button class="btn small ${pressed ? "" : "secondary"}" data-edit="${act}">${label}</button>`;

  /** The office starts below the open toolbar, so nothing of it hides behind. */
  const below = () => {
    const canvas = host.wrap.querySelector<HTMLElement>("#office");
    if (canvas) canvas.style.top = on ? `${bar.offsetHeight + 8}px` : "";
  };
  /** Takes back the moves the editor made, and no others: someone moved since then stays where they are. */
  function reseat(moves: (Seated | undefined)[]): void {
    const back = new Map<string, Seated>();
    for (const s of moves) if (s) back.set(s.id, { id: s.id, from: back.get(s.id)?.from ?? s.from, to: s.to });
    const now = host.seats();
    for (const s of back.values()) if (now[s.id] === s.to && s.from !== s.to) host.seat(s.id, s.from);
  }
  const warning = () => {
    const full = noSpace();
    // Outside edit mode the button starts editing first, then makes the room.
    return full.length ? `<div class="editwarn">${full.map((f) => `${esc(t("noSpace", { name: f.label }))} ${button(`grow:${f.area}`, t("makeRoom"))}`).join(" ")}</div>` : "";
  };
  function render(): void {
    showHandles(on && tool === "move");
    window.requestAnimationFrame(below);
    bar.className = on ? "open" : "";
    if (!on) {
      bar.innerHTML = button("start", t("editOffice")) + warning();
      return;
    }
    const tools: Tool[] = ["move", "paint", "door", "style", "add", "delete"];
    let row = tools.map((x) => button(`tool:${x}`, t(`tool_${x}`), tool === x)).join("");
    if (tool === "paint") {
      const areas = [[COMMON, t("areaCommon")], [BREAK, t("areaBreak")], [OUT, t("areaOut")], ...host.rooms().map((r) => [`room:${r.id}`, r.name])];
      row += `<select id="editArea">${areas.map(([v, l]) => opt(v!, l!, area)).join("")}</select>
        <input id="editRoomName" type="text" maxlength="40" placeholder="${t("roomNamePh")}"/>${button("room", t("roomAdd"))}`;
    }
    if (tool === "style") {
      row += `<select id="editFloorStyle">${["", ...Object.keys(FLOORS)].map((v) => opt(v, t(v ? `floor_${v}` : "floorTheme"), floorStyle)).join("")}</select>
        <select id="editWallStyle">${["", ...Object.keys(WALLS)].map((v) => opt(v, t(v ? `wall_${v}` : "wallTheme"), wallStyle)).join("")}</select>
        <select id="editWindows">${WINDOWS.map((v) => opt(v, t(v ? `win_${v}` : "winTheme"), map().windows ?? "")).join("")}</select>`;
    }
    if (tool === "add") row += `<select id="editKind">${KINDS.map((k) => opt(k, t(`thing_${k}`), kind)).join("")}</select>`;
    row += `<span class="grow"></span>${button("undo", t("editUndo"))}${button("auto", t("editAuto"))}${button("cancel", t("rulesCancel"))}${button("save", t("editSave"), true)}`;
    bar.innerHTML = `<div class="editrow">${row}</div><div class="small">${t(`hint_${tool}`)}</div>${warning()}`;
  }

  function stop(): void {
    on = false;
    tool = "move";
    history = [];
    setPreview(undefined);
    editStop();
    host.refresh();
    render();
  }

  function begin(): boolean {
    if (!editStart()) return false;
    on = true;
    history = [];
    host.refresh();
    render();
    return true;
  }

  bar.addEventListener("change", (e) => {
    const el = e.target as HTMLSelectElement;
    if (el.id === "editArea") area = el.value;
    if (el.id === "editFloorStyle") floorStyle = el.value;
    if (el.id === "editWallStyle") wallStyle = el.value;
    if (el.id === "editKind") kind = el.value;
    if (el.id === "editWindows") changeMap({ ...map(), windows: el.value || undefined });
  });
  bar.addEventListener("click", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-edit]");
    if (!el) return;
    const [act, arg] = el.dataset.edit!.split(/:(.*)/);
    if (act === "start") {
      begin();
    } else if (act === "tool") {
      tool = arg as Tool;
      render();
    } else if (act === "undo") {
      const last = history.pop();
      if (last) {
        editFloor(last.floor);
        reseat([last.seat]);
      }
      host.refresh();
      render();
    } else if (act === "cancel") {
      reseat(history.map((h) => h.seat));
      stop();
    }
    else if (act === "save") {
      const draft = editFloor()!;
      stop();
      host.save(draft);
    } else if (act === "auto") {
      void host.ask(t("floorResetConfirm"), t("floorResetOk")).then((ok) => {
        if (!ok) return;
        stop();
        host.save(null);
      });
    } else if (act === "grow") {
      if (!on && !begin()) return;
      const next = grown(arg!);
      if (next) change(next);
    }
    else if (act === "room") {
      const name = bar.querySelector<HTMLInputElement>("#editRoomName")!.value.trim();
      if (!name) return;
      // shortcut: the room is opened at once, not on Save; Cancel leaves it in the list without floor.
      void host.addRoom(name).then((id) => {
        if (id) area = `room:${id}`;
        render();
      });
    }
  });

  const cellOf = (x: number, y: number): [number, number] => [Math.floor(x / T), Math.floor((y - WALL) / T)];
  const WALL = 34;
  const paintChar = (m: FloorMap) => (area.startsWith("room:") ? roomChar(m, area.slice(5)) : area);

  render();
  return {
    active: () => on,
    /** True when the current tool owns the pointer; the move tool leaves it to the ordinary drag. */
    down(x: number, y: number): boolean {
      if (!on) return false;
      const py = y - WALL;
      if (tool === "move") {
        const edge = edgeAt(map(), x, py);
        if (edge) pull = { edge, floor: editFloor()! };
        return !!edge;
      }
      if (tool === "paint") from = cellOf(x, y);
      else if (tool === "door") changeMap(toggleDoor(map(), x, py));
      else if (tool === "style") {
        const ch = map().cells[Math.floor(py / T)]?.[Math.floor(x / T)];
        if (ch && ch !== OUT) changeMap({ ...map(), styles: { ...map().styles, [ch]: { floor: floorStyle || undefined, wall: wallStyle || undefined } } });
      } else if (tool === "add") {
        changeMap({ ...map(), extra: [...map().extra, { id: `x${Date.now().toString(36)}`, kind, x: Math.round(x - 8), y: Math.round(y - 8) }] });
      } else {
        const key = pieceAt(x, y);
        if (!key) return true;
        const m = map();
        changeMap(key.startsWith("x:") ? { ...m, extra: m.extra.filter((e) => `x:${e.id}` !== key) } : { ...m, hidden: [...m.hidden, key] });
      }
      return true;
    },
    /** Follows the pointer; answers with the cursor to show over a border. */
    move(x: number, y: number): string {
      if (from) setPreview([from, cellOf(x, y)]);
      if (pull) {
        const line = Math.round((pull.edge.axis === "x" ? x : y - WALL) / T);
        editFloor({ ...pull.floor, map: moveEdge(pull.floor.map!, pull.edge, line) });
      }
      const edge = pull?.edge ?? (on && tool === "move" ? edgeAt(map(), x, y - WALL) : undefined);
      return edge ? (edge.axis === "x" ? "ew-resize" : "ns-resize") : "";
    },
    up(x: number, y: number): void {
      if (pull) {
        const { floor } = pull;
        pull = undefined;
        if (editFloor()!.map !== floor.map) change(editFloor()!, floor);
        return;
      }
      if (!from) return;
      const [ax, ay] = from, [bx, by] = cellOf(x, y);
      from = undefined;
      setPreview(undefined);
      const m = { ...map(), rooms: { ...map().rooms } };
      changeMap(paint(m, ax, ay, bx, by, paintChar(m)));
    },
    /** A desk or a piece was let go with the move tool. */
    moved: (next: Floor, before: Floor, seat?: Seated) => change(next, before, seat),
    refresh: render,
  };
}
