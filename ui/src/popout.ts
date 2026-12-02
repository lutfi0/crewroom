// A conversation's terminal in a window of its own, for a second screen. It joins the same terminal the
// desk shows: the tool keeps running, nothing restarts, and closing this window puts it back in the desk.
import "./bridge.js";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { setLang, t } from "./i18n.js";
import { wireLinks } from "./termlinks.js";
import type { TermApi, TermData } from "./desk.js";

const api = (window as unknown as { crewroom?: { term: TermApi & { popin(key: string): Promise<unknown> }; openLink(url: string): Promise<unknown> } }).crewroom;
const term = api?.term;
const q = new URLSearchParams(location.search);
let key = q.get("key") ?? "";
setLang(q.get("lang") === "tr" ? "tr" : "en");
document.documentElement.lang = q.get("lang") === "tr" ? "tr" : "en";
const title = q.get("title") || "Crewroom";
document.title = `${title} · Crewroom`;
document.getElementById("name")!.textContent = title;
const back = document.getElementById("back") as HTMLButtonElement;
back.textContent = t("deskPopBack");
back.title = t("deskPopBackHint");

const host = document.getElementById("term")!;
const x = new Terminal({
  fontFamily: '"Cascadia Mono", Consolas, ui-monospace, monospace',
  fontSize: 13,
  cursorBlink: true,
  scrollback: 5000,
  theme: { background: "#17141b", foreground: "#efe6d4", cursor: "#ffcc33", cursorAccent: "#17141b", selectionBackground: "#5a4f66" },
});
const fit = new FitAddon();
x.loadAddon(fit);
wireLinks(x, (url) => void api?.openLink(url).catch(() => undefined));
x.open(host);
fit.fit();

let id: number | undefined;
let seen = 0;
let joined = false;
const early: TermData[] = [];
const draw = (e: TermData) => {
  if (e.end <= seen) return;
  seen = e.end;
  x.write(e.data);
};

x.attachCustomKeyEventHandler((e) => {
  if (e.type !== "keydown") return true;
  if (e.ctrlKey && e.shiftKey && e.code === "KeyC") {
    const picked = x.getSelection();
    if (picked) void navigator.clipboard.writeText(picked).catch(() => undefined);
    return false;
  }
  // Ctrl+V is left to the page, whose paste the terminal then types in.
  return !(e.ctrlKey && !e.shiftKey && !e.altKey && e.code === "KeyV");
});

if (!term || !key) {
  host.innerHTML = `<div id="note">${t("deskPopGone")}</div>`;
} else {
  term.onData((e) => {
    if (e.key !== key) return;
    if (!joined) return void early.push(e);
    // Late output of an earlier terminal of this conversation is not this one's.
    if (e.id === undefined || id === undefined || e.id === id) draw(e);
  });
  term.onExit((e) => {
    if (e.key !== key || (e.id !== undefined && id !== undefined && e.id !== id)) return;
    x.write(`\r\n\x1b[2m[${t("deskEnded")}]\x1b[0m\r\n`);
  });
  // A new conversation gets its real key once its tool has written it.
  term.onMoved((e) => {
    if (e.from === key) key = e.to;
  });
  x.onData((data) => void term.write(key, data).catch(() => undefined));
  x.onResize(({ cols, rows }) => void term.resize(key, cols, rows).catch(() => undefined));
  back.addEventListener("click", () => void term.popin(key).catch(() => window.close()));
  void term.open(key, x.cols, x.rows).then(
    (r) => {
      id = r.id;
      draw({ key, data: r.replay, end: r.end, id: r.id });
      joined = true;
      for (const e of early.splice(0)) if (e.id === undefined || e.id === id) draw(e);
      // The terminal was the desk's size until now; it takes this window's.
      void term.resize(key, x.cols, x.rows).catch(() => undefined);
      x.focus();
    },
    () => {
      host.innerHTML = `<div id="note">${t("deskPopGone")}</div>`;
    },
  );
  new ResizeObserver(() => fit.fit()).observe(host);
}
