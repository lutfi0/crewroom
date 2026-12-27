// The office tabs in the header: which office is open, opening another, and what can be done with one.
import { t } from "./i18n.js";

export interface OfficeTab {
  id: string;
  name: string;
  /** Whether other offices may look in, ask and hand work over. */
  open: boolean;
  current: boolean;
  waiting: number;
  working: number;
}

export interface OfficeActions {
  /** Asks for a name; nothing when the person gives none. */
  name(title: string, ok: string, value: string): Promise<string | undefined>;
  confirm(message: string, ok: string): Promise<boolean>;
  /** Asks what a new office is called and who comes along, then opens it. */
  add(): void;
  open(id: string): void;
  rename(id: string, name: string): void;
  letIn(id: string, open: boolean): void;
  remove(id: string): void;
}

const esc = (s: unknown) => String(s ?? "").replace(/[&<>"']/g, (ch) => `&#${ch.charCodeAt(0)};`);

/** The tabs of `nav`, redrawn only when they change. One office shows just the button to open another. */
export function officeTabs(nav: HTMLElement, list: OfficeTab[], company: string, act: OfficeActions): void {
  const many = list.length > 1;
  const named = (o: OfficeTab) => o.name || company || t("officeMain");
  const tab = (o: OfficeTab) => {
    const busy = o.current ? "" : `${o.waiting ? `<span class="dot waiting"></span>${o.waiting}` : ""}${o.working ? `<span class="dot working"></span>${o.working}` : ""}`;
    return `<button class="tab ${o.current ? "on" : ""}" data-office="${esc(o.id)}" title="${esc(t(o.open ? "officeIsOpen" : "officeIsClosed"))}">${esc(named(o))}${busy}</button>`;
  };
  const html =
    (many ? list.map(tab).join("") + `<button class="tab" data-office-menu title="${esc(t("officeMenu"))}">⋯</button>` : "") +
    `<button class="tab" data-office-new>+ ${esc(t("officeNew"))}</button>`;
  if (nav.dataset.html !== html) {
    nav.dataset.html = html;
    nav.innerHTML = html;
  }
  nav.onclick = (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("button");
    if (!el) return;
    const current = list.find((o) => o.current);
    if (el.hasAttribute("data-office-new")) act.add();
    else if (el.hasAttribute("data-office-menu") && current) menu(el, current, named(current), act);
    else if (el.dataset.office && el.dataset.office !== current?.id) act.open(el.dataset.office);
  };
}

function menu(at: HTMLElement, o: OfficeTab, name: string, act: OfficeActions): void {
  document.querySelector(".officemenu")?.remove();
  const box = document.createElement("div");
  box.className = "officemenu";
  const item = (what: string, label: string) => `<button class="btn small secondary" data-om="${what}">${esc(label)}</button>`;
  // The first office is the one the others grew from: it stays.
  box.innerHTML = item("rename", t("officeRename")) + item("open", t(o.open ? "officeClose" : "officeOpen")) + (o.id === "main" ? "" : item("remove", t("officeRemove")));
  const r = at.getBoundingClientRect();
  box.style.left = `${r.left}px`;
  box.style.top = `${r.bottom + 4}px`;
  const gone = (e: Event) => {
    if (box.contains(e.target as Node)) return;
    box.remove();
    document.removeEventListener("pointerdown", gone, true);
  };
  document.addEventListener("pointerdown", gone, true);
  box.onclick = (e) => {
    const what = (e.target as HTMLElement).closest<HTMLElement>("[data-om]")?.dataset.om;
    if (!what) return;
    box.remove();
    document.removeEventListener("pointerdown", gone, true);
    if (what === "open") act.letIn(o.id, !o.open);
    else if (what === "rename") void act.name(t("officeRename"), t("officeSave"), name).then((n) => n && act.rename(o.id, n));
    else void act.confirm(t("officeRemoveConfirm", { name }), t("officeRemove")).then((ok) => ok && act.remove(o.id));
  };
  document.body.appendChild(box);
}
