// Defines window.crewroom (one method per Tauri command) for the interface.
// Each method maps to a Tauri command (channel "member:setFolders" -> "member_set_folders").
// Positional arguments become the named arguments of the command (camelCase here, snake_case in Rust).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

const inTauri = typeof (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ !== "undefined";

const call =
  (command: string, names: string[] = []) =>
  (...args: unknown[]) => {
    const payload: Record<string, unknown> = {};
    names.forEach((n, i) => {
      if (args[i] !== undefined) payload[n] = args[i];
    });
    return invoke(command, payload);
  };

const api = {
  get: call("office_get"),
  onboardBuild: call("onboard_build", ["mode", "tool"]),
  onboardFinish: call("onboard_finish"),
  sort: call("office_sort"),
  updateMember: call("member_update", ["id", "patch"]),
  mergeMember: call("member_merge", ["from", "into"]),
  removeMember: call("member_remove", ["id"]),
  moveSession: call("session_move", ["key", "target"]),
  hideSession: call("session_hide", ["key", "original"]),
  termNew: call("term_new", ["member", "tool", "cols", "rows", "cwd"]),
  leadAdd: call("lead_add"),
  jobStart: call("job_start", ["id", "cols", "rows"]),
  jobRefuse: call("job_refuse", ["id"]),
  jobStop: call("job_stop", ["id"]),
  connect: call("connect_set", ["on"]),
  connectTest: call("connect_test"),
  open: call("member_open", ["id"]),
  current: call("member_current", ["id"]),
  peek: call("session_peek", ["key"]),
  openSession: call("session_open", ["key"]),
  ack: call("member_ack", ["id"]),
  deskAck: call("desk_ack", ["keys"]),
  start: call("member_start", ["id", "requested"]),
  openSite: call("open_site", ["url"]),
  openLink: call("open_link", ["url"]),
  handoff: call("member_handoff", ["id"]),
  startHandoff: call("handoff_start", ["launcherId", "path", "cwd", "memberId"]),
  rulesDraft: call("member_rules_draft", ["id"]),
  rulesSave: call("member_rules_save", ["id", "draft"]),
  rulesRemove: call("member_rules_remove", ["id"]),
  folders: call("member_folders", ["id"]),
  setFolders: call("member_set_folders", ["id", "paths"]),
  workFolders: call("member_work_folders", ["id"]),
  setWorkFolders: call("member_set_work_folders", ["id", "paths"]),
  addRoom: call("room_add", ["name"]),
  renameRoom: call("room_rename", ["id", "name"]),
  removeRoom: call("room_remove", ["id"]),
  lockRoom: call("room_lock", ["id", "locked"]),
  seatMember: call("member_seat", ["id", "room"]),
  saveFloor: call("floor_save", ["floor"]),
  roomNotes: call("room_notes", ["id"]),
  suggestTool: call("member_suggest_tool", ["id"]),
  setTool: call("member_set_tool", ["id", "launcherId"]),
  setPersona: call("member_set_persona", ["id", "persona"]),
  setSettings: call("settings_set", ["patch"]),
  reset: call("crew_reset"),
  openData: call("open_data"),
  remoteGet: call("remote_get"),
  remoteSet: call("remote_set", ["patch"]),
  remotePair: call("remote_pair"),
  remoteRevoke: call("remote_revoke", ["id"]),
  remoteOpen: call("remote_open"),
  remoteSetPin: call("remote_set_pin", ["pin"]),
  updateInstall: call("update_install"),
  updateCheck: call("update_check"),
  deskRename: call("desk_rename", ["key", "title"]),
  openArchive: call("open_archive"),
  openObsidian: call("open_obsidian"),
  addMember: call("member_add", ["name", "role", "folder"]),
  moveMember: call("member_move", ["id", "office"]),
  previewBuild: call("office_build_preview", ["folders"]),
  buildOffice: call("office_build", ["folders"]),
  addOffice: call("office_add", ["name"]),
  switchOffice: call("office_switch", ["id"]),
  renameOffice: call("office_rename", ["id", "name"]),
  openOffice: call("office_open", ["id", "open"]),
  removeOffice: call("office_remove", ["id"]),
  deskList: call("desk_list"),
  deskRead: call("desk_read", ["key", "all", "latest"]),
  deskPicture: call("desk_picture", ["path"]),
  deskReveal: call("desk_reveal", ["path"]),
  onUpdate: (fn: (v: unknown) => void) => {
    void listen<unknown>("office:update", (e) => fn(e.payload));
  },
  onSelect: (fn: (id: string) => void) => {
    void listen<string>("office:select", (e) => fn(e.payload));
  },
  term: {
    open: call("term_open", ["key", "cols", "rows"]),
    write: call("term_write", ["key", "data"]),
    resize: call("term_resize", ["key", "cols", "rows"]),
    close: call("term_close", ["key"]),
    popout: call("term_popout", ["key", "title", "lang"]),
    popin: call("term_popin", ["key"]),
    popped: call("term_popped"),
    onPopped: (fn: (keys: string[]) => void) => {
      void listen<string[]>("term:popped", (e) => fn(e.payload));
    },
    onData: (fn: (e: unknown) => void) => {
      void listen<unknown>("term:data", (e) => fn(e.payload));
    },
    onExit: (fn: (e: unknown) => void) => {
      void listen<unknown>("term:exit", (e) => fn(e.payload));
    },
    onMoved: (fn: (e: unknown) => void) => {
      void listen<unknown>("term:moved", (e) => fn(e.payload));
    },
  },
  /** Asks before the window closes; `fn` resolves false to keep it open. */
  onClose: (fn: () => Promise<boolean>) => {
    void getCurrentWindow().onCloseRequested(async (e) => {
      if (!(await fn())) e.preventDefault();
    });
  },
};

// Outside Tauri (plain browser) leave window.crewroom unset so the renderer falls back to its demo data.
if (inTauri) (window as unknown as { crewroom: typeof api }).crewroom = api;

// The Tauri window has no native title bar (decorations off), with an
// overlay: the page's own #top bar is the title bar, so it drags the window and the minimise / maximise /
// close buttons are drawn here, at the same place Windows drew them.
function setupChrome(): void {
  const top = document.getElementById("top");
  if (!top || document.getElementById("winctl")) return;
  const win = getCurrentWindow();
  const interactive = "button, select, label, a, input, textarea";
  top.addEventListener("mousedown", (e) => {
    if (e.button !== 0 || (e.target as Element).closest(interactive)) return;
    if (e.detail === 2) void win.toggleMaximize();
    else void win.startDragging();
  });
  const glyph = {
    min: '<svg width="10" height="10" viewBox="0 0 10 10"><path d="M0 5.5h10" stroke="currentColor" fill="none"/></svg>',
    max: '<svg width="10" height="10" viewBox="0 0 10 10"><rect x="0.5" y="0.5" width="9" height="9" stroke="currentColor" fill="none"/></svg>',
    close: '<svg width="10" height="10" viewBox="0 0 10 10"><path d="M0 0l10 10M10 0L0 10" stroke="currentColor" fill="none"/></svg>',
  };
  const ctl = document.createElement("div");
  ctl.id = "winctl";
  ctl.innerHTML = `<button class="wc" data-w="min" tabindex="-1" aria-label="Minimise">${glyph.min}</button><button class="wc" data-w="max" tabindex="-1" aria-label="Maximise">${glyph.max}</button><button class="wc close" data-w="close" tabindex="-1" aria-label="Close">${glyph.close}</button>`;
  ctl.addEventListener("click", (e) => {
    const w = (e.target as Element).closest("[data-w]")?.getAttribute("data-w");
    if (w === "min") void win.minimize();
    else if (w === "max") void win.toggleMaximize();
    else if (w === "close") void win.close();
  });
  document.body.appendChild(ctl);
}
if (inTauri) {
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", setupChrome);
  else setupChrome();
}
