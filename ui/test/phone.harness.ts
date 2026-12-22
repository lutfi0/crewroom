// The phone's page (ui/remote) with a made-up computer behind it: what it draws, what it sends and
// what it does when the computer says no. Run by test/run.mjs like the other harnesses.
type Json = Record<string, unknown>;
interface Sent { url: string; body: Json }

const w = window as unknown as Record<string, unknown>;
const sent: Sent[] = [];
const TALK = { title: "Kapı işi", started: "2026-12-20T10:00:00Z", tool: "claude-code", new: false };
const computer: { paired: boolean; offline: boolean; refuse?: string; locked?: boolean; chat: Json; status: Json; talk?: Json; member?: Json; uploads: string[] } = {
  paired: true,
  offline: false,
  chat: { who: "Yönetici", lead: true, turns: [], talk: TALK, open: true, question: null, sending: null },
  status: { jobs: [], members: [] },
  uploads: [],
};

window.fetch = (async (url: string, init?: RequestInit) => {
  if (computer.offline) throw new Error("offline");
  const reply = (status: number, body: Json) => ({ ok: status < 300, status, json: async () => structuredClone(body) });
  if (init?.method === "POST" && url === "/api/upload") {
    if (!computer.paired) return reply(401, { error: "not-paired" });
    const blob = init.body as Blob;
    computer.uploads.push(blob.type);
    sent.push({ url, body: { type: blob.type, size: blob.size } });
    return blob.type.startsWith("image/") ? reply(200, { id: `p${computer.uploads.length}` }) : reply(409, { error: "not-a-picture" });
  }
  if (init?.method === "POST") {
    const body = JSON.parse(String(init.body)) as Json;
    sent.push({ url, body });
    if (url === "/api/pair") {
      if (body.code !== "GOODCODE") return reply(401, { error: "bad-code" });
      computer.paired = true;
      return reply(200, {});
    }
    if (url === "/api/unlock") {
      if (body.pin !== "2580") return reply(403, { error: "wrong-pin" });
      computer.locked = false;
      return reply(200, {});
    }
    if (url === "/api/act" && computer.locked && !["refuse", "stop", "stopAll", "awayStop"].includes(String(body.kind))) return reply(423, { error: "locked" });
    return computer.refuse ? reply(409, { error: computer.refuse }) : reply(200, {});
  }
  if (!computer.paired) return reply(401, { error: "not-paired" });
  if (url.startsWith("/api/member/")) return computer.member ? reply(200, computer.member) : reply(404, { error: "not-found" });
  return reply(200, url === "/api/manager" ? computer.chat : url.startsWith("/api/talk/") ? computer.talk! : computer.status);
}) as typeof fetch;

// This page is opened from a file: there are no pictures behind the addresses and its own address
// cannot be changed. Both work when the computer serves it.
let picturesGone = false;
window.addEventListener("error", (e) => {
  if (!picturesGone && e.target instanceof HTMLImageElement) e.stopImmediatePropagation();
}, true);
history.replaceState = () => undefined;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const one = <T extends Element = HTMLElement>(q: string) => document.querySelector<T & HTMLElement>(q);
const all = (q: string) => [...document.querySelectorAll<HTMLElement>(q)];
const problems: string[] = [];
const check = (ok: unknown, what: string) => {
  if (!ok) problems.push(what);
};
/** Waits for the page to get there; the page asks the computer every couple of seconds. */
async function until(ready: () => unknown, what: string): Promise<boolean> {
  for (let i = 0; i < 60; i++) {
    if (ready()) return true;
    await sleep(200);
  }
  problems.push(`never happened: ${what}`);
  return false;
}
const says = (role: "person" | "assistant", text: string, more: Json = {}) => ({ role, text, steps: 0, pictures: [], ...more });
const chat = (turns: Json[], more: Json = {}) => (computer.chat = { who: "Yönetici", lead: true, turns, talk: TALK, open: true, question: null, sending: null, ...more });
const pixel = (turns: Json[], more: Json = {}) => (computer.member = { id: "pixel", who: "Pixel", lead: false, turns, talk: TALK, open: false, question: null, asks: [], sending: null, ...more });
/** Picks pictures in the phone's file chooser. */
const choose = (...files: File[]) => {
  const chooser = one<HTMLInputElement>("#chooser")!;
  const dt = new DataTransfer();
  for (const f of files) dt.items.add(f);
  chooser.files = dt.files;
  chooser.dispatchEvent(new Event("change"));
};
const PNG = () => new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])], "shot.png", { type: "image/png" });
const type = (text: string) => {
  one<HTMLTextAreaElement>("#message")!.value = text;
  one<HTMLButtonElement>("#composer button[type=submit]")!.click();
};
/** A phone's width: nothing may push the page sideways. */
const fitsWidth = () => {
  const main = one("#main")!;
  return main.scrollWidth <= main.clientWidth + 1;
};

const SCENARIOS: Record<string, { what: string; before?: () => void; run: () => Promise<void> }> = {
  phoneMarkdown: {
    what: "An answer with a heading, lists, a table, code and links is drawn as such and fits a phone",
    async run() {
      chat([
        says("person", "**bunu** olduğu gibi göster"),
        says(
          "assistant",
          "## Durum\nUnity **bitirdi**, `npm test` geçti.\n\n- birinci madde\n  devamı\n- ikinci\n  - içteki\n1. sıralı\n\n| İş | Kim | Açıklama |\n|---|:--:|---|\n| Kapı | Unity | çok uzun bir açıklama çok uzun bir açıklama çok uzun bir açıklama |\n\n```js\nconst veryLongLine = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa';\n```\n> not\n\nBak: https://example.com/a_b. [rapor](https://example.com/r) ve [dosya](C:\\x\\y.md)",
          { steps: 3 },
        ),
      ]);
      if (!(await until(() => one(".msg.assistant table"), "the table is drawn"))) return;
      const answer = one(".msg.assistant")!;
      check(one(".msg.person")!.textContent === "**bunu** olduğu gibi göster", "what the person wrote is shown as written");
      check(answer.querySelector(".h")?.textContent === "Durum", "heading");
      check([...answer.querySelectorAll("b")].some((b) => b.textContent === "bitirdi"), "bold");
      check(answer.querySelector("p code")?.textContent === "npm test", "inline code");
      check(answer.querySelectorAll(".item").length === 4, `four list items, got ${answer.querySelectorAll(".item").length}`);
      check(answer.querySelector(".item")?.textContent === "•birinci madde devamı", "a wrapped item stays one");
      check(answer.querySelector(".item.d1")?.textContent === "•içteki", "a nested item is indented");
      check(answer.querySelectorAll("th").length === 3 && answer.querySelectorAll("td").length === 3, "table cells");
      check(answer.querySelector("pre code")?.textContent?.startsWith("const veryLongLine"), "code block, without its fence");
      check(answer.querySelector("blockquote")?.textContent === "not", "quote");
      const links = [...answer.querySelectorAll("a")].map((a) => a.getAttribute("href"));
      check(links.join() === "https://example.com/a_b,https://example.com/r", `links: ${links.join()}`);
      check(answer.textContent!.includes("dosya") && !answer.textContent!.includes("y.md"), "a file link shows its name only");
      check(!/```|\*\*|\|---/.test(answer.textContent!), "no marks left over");
      check(answer.querySelector(".steps")?.textContent?.includes("3"), "step count");
      check(fitsWidth(), "the page does not scroll sideways");
    },
  },
  phoneHostile: {
    what: "Markup and script addresses in a conversation stay plain text",
    async run() {
      chat([says("assistant", '<img src=x onerror="window.hit=1"> [tıkla](javascript:window.hit=1)\n\n| <b>a</b> |\n|---|\n| <script>window.hit=1</script> |')]);
      if (!(await until(() => one(".msg table"), "drawn"))) return;
      check(!one(".msg img, .msg script, .msg a, .msg td b"), "no element was made from the text");
      check(one(".msg")!.textContent!.includes("<img src=x"), "the markup is readable as text");
      check(w.hit === undefined, "nothing ran");
    },
  },
  phonePictures: {
    what: "Pictures are fetched by their id, shown within the screen and enlarged on a tap",
    async run() {
      chat([says("assistant", "Ekran görüntüsü:", { pictures: [{ id: "aa11", name: "shot.png" }, { id: "bb22", name: "" }] })]);
      if (!(await until(() => all(".pic img").length === 2, "two pictures"))) return;
      check(all(".pic img").map((i) => i.getAttribute("src")).join() === "/api/picture/aa11,/api/picture/bb22", "addresses");
      check(one(".pic small")?.textContent === "shot.png", "the file's name");
      const pic = one(".pic")!;
      pic.click();
      check(pic.classList.contains("big"), "enlarged");
      chat([says("assistant", "Ekran görüntüsü:", { pictures: [{ id: "aa11", name: "shot.png" }, { id: "bb22", name: "" }] }), says("assistant", "Başka bir şey.")]);
      await until(() => all(".msg").length === 2, "the next answer");
      check(one(".pic")!.classList.contains("big"), "stays enlarged when the page is redrawn");
      check(fitsWidth(), "the page does not scroll sideways");
      picturesGone = true;
      chat([says("assistant", "Silinmiş görsel:", { pictures: [{ id: "cc33", name: "gone.png" }] })]);
      await until(() => one(".msg")?.textContent?.includes("Silinmiş") && !one(".pic"), "a picture that is gone leaves no broken frame");
    },
  },
  phoneQuestion: {
    what: "A permission question is shown line by line; the person answers it with the PIN, lasting answers stay at the computer",
    async run() {
      computer.locked = true;
      chat([], { asks: [{ id: "q1", who: "Unity", lines: ["Bash command", "npm test", "Do you want to proceed?"], options: [{ text: "Yes", here: true }, { text: "Yes, and don't ask again", here: false }, { text: "No", here: true }] }] });
      if (!(await until(() => one(".card .answer"), "the question"))) return;
      check(one(".card b")?.textContent?.startsWith("Unity"), "who asks");
      check(one(".card .said")?.textContent === "Bash command\nnpm test\nDo you want to proceed?", "the lines");
      check(getComputedStyle(one(".card .said")!).whiteSpace === "pre-wrap", "each on its own line");
      const answers = () => all(".card .answer") as HTMLButtonElement[];
      check(answers().map((b) => b.disabled).join() === "false,true,false", "the lasting answer cannot be tapped");
      answers()[2]!.click();
      if (!(await until(() => !one("#pinbox")!.hidden, "the PIN is asked for"))) return;
      const pin = one<HTMLInputElement>("#pinbox input")!;
      const ok = one<HTMLButtonElement>("#pinbox button")!;
      pin.value = "1111";
      ok.click();
      await until(() => one("#pinbox p")!.textContent, "a wrong PIN is said");
      check(!one("#pinbox")!.hidden, "still asking");
      pin.value = "2580";
      ok.click();
      await until(() => one("#pinbox")!.hidden && sent.filter((s) => s.url === "/api/act").length === 2, "answered after the PIN");
      const done = sent.at(-1)!.body;
      check(done.kind === "answer" && done.id === "q1" && done.option === 2, `answered: ${JSON.stringify(done)}`);
    },
  },
  phoneJobs: {
    what: "A waiting job is started or declined, and work is stopped on a second tap",
    async run() {
      computer.locked = false;
      chat([], { waiting: [{ id: "j1", to: "Unity", task: "Add the button.", why: "for the phone", folder: null, carriesOn: true }] });
      if (!(await until(() => one(".card.job"), "the job"))) return;
      const acts = () => sent.filter((s) => s.url === "/api/act").map((s) => s.body);
      one<HTMLButtonElement>(".card.job .go")!.click();
      await until(() => acts().length === 1, "started");
      one<HTMLButtonElement>(".card.job .plain")!.click();
      await until(() => acts().length === 2, "declined");
      check(JSON.stringify(acts()) === JSON.stringify([{ kind: "start", id: "j1" }, { kind: "refuse", id: "j1" }]), JSON.stringify(acts()));
      check(fitsWidth(), "fits the screen");
      computer.status = { jobs: [{ id: "j2", to: "Priso", task: "Long work", state: "running" }], members: [] };
      one<HTMLButtonElement>('#tabs [data-tab="status"]')!.click();
      if (!(await until(() => one(".row button"), "a stop button"))) return;
      const before = acts().length;
      one<HTMLButtonElement>(".row button")!.click();
      await sleep(400);
      check(acts().length === before, "one tap only asks");
      one<HTMLButtonElement>(".row button")!.click();
      await until(() => acts().length === before + 1, "stopped");
      one<HTMLButtonElement>(".wide-button")!.click();
      one<HTMLButtonElement>(".wide-button")!.click();
      await until(() => acts().at(-1)!.kind === "stopAll", "all stopped");
    },
  },
  phoneWatch: {
    what: "Crewroom's notes are not shown as the person's words; a job or a colleague opens to what they are doing",
    async run() {
      chat([{ role: "note", text: "A note from Crewroom, not from the person.", steps: 0, pictures: [] }, says("assistant", "Unity'ye verdim.")]);
      if (!(await until(() => one(".sysnote"), "the note"))) return;
      check(!one(".msg.person"), "not a message of the person's");
      computer.status = { jobs: [{ id: "j2", to: "Unity", task: "Long work", state: "running" }], members: [{ id: "u", name: "Unity", presence: "working", label: "x", lead: false, limited: false }] };
      computer.talk = { who: "Unity", task: "Long work", turns: [says("assistant", "Kapı menüsünü düzelttim.")], asks: [] };
      one<HTMLButtonElement>('#tabs [data-tab="status"]')!.click();
      if (!(await until(() => one(".row.opens"), "rows that open"))) return;
      one<HTMLElement>(".row.opens")!.click();
      if (!(await until(() => one("main .msg.assistant"), "their conversation"))) return;
      check(one("main h2")?.textContent === "Unity" && one("main")!.textContent!.includes("Kapı menüsünü"), "who and what");
      check(one("#composer")!.hidden, "read only");
      check(fitsWidth(), "fits the screen");
      one<HTMLButtonElement>("main button.link")!.click();
      await until(() => one(".row.opens"), "back to the list");
    },
  },
  phoneSend: {
    what: "A message is sent once; it stays in the box when the computer refuses it or cannot be reached",
    async run() {
      chat([]);
      if (!(await until(() => !one("#composer")!.hidden, "the box"))) return;
      const box = one<HTMLTextAreaElement>("#message")!;
      computer.refuse = "asking";
      type("  merhaba\nikinci satır ");
      await until(() => one("main .error"), "why it was refused");
      check(box.value.includes("merhaba"), "kept when refused");
      computer.refuse = undefined;
      computer.offline = true;
      type(box.value);
      await until(() => one("#state.bad"), "offline is said");
      check(box.value.includes("merhaba"), "kept when offline");
      computer.offline = false;
      type(box.value);
      await until(() => !box.value, "cleared once taken");
      check(!one("main .error"), "the old reason is gone");
      const last = sent.at(-1)!;
      check(last.url === "/api/manager" && last.body.text === "merhaba\nikinci satır" && last.body.new === false, `sent: ${JSON.stringify(last.body)}`);
      const count = sent.length;
      type("   ");
      await sleep(500);
      check(sent.length === count, "an empty message is not sent");
    },
  },
  phoneStates: {
    what: "A message on its way, why it failed, and a new conversation",
    async run() {
      chat([says("person", "önceki")], { sending: { text: "yolda", typed: false, error: null } });
      if (!(await until(() => one(".msg.pending"), "the message on its way"))) return;
      chat([says("person", "önceki")], { sending: { text: "yolda", typed: false, error: "open-elsewhere" } });
      await until(() => one("main .error")?.textContent?.length, "the reason");
      check(!/open-elsewhere/.test(one("main .error")!.textContent!), "in words, not a code");
      chat([says("person", "önceki")]);
      await until(() => !one(".msg.pending"), "gone once it arrived");
      check(one(".talk")?.textContent?.includes("Kapı işi"), "which conversation it is");
      one<HTMLButtonElement>("main button.link")!.click();
      await until(() => one(".card.fresh"), "says the next message opens a new conversation");
      check(!one(".msg"), "the old conversation is not shown as the new one");
      type("yeni iş");
      await until(() => sent.length, "sent");
      check(sent.at(-1)!.body.new === true, "asks for a new conversation");
      // Until the computer has opened it, no conversation is claimed, least of all the old one.
      chat([], { talk: null, sending: { text: "yeni iş", typed: false, error: null, fresh: true } });
      await until(() => one("main")!.textContent!.includes("yeni sohbet açılıyor") || one("main")!.textContent!.includes("new conversation on the computer"), "opening a new one is said");
      check(!one(".talk") && !one(".card.fresh"), "no conversation is named yet");
      chat([], { talk: { title: null, started: "2026-12-22T09:00:00Z", tool: "claude-code", new: true }, sending: { text: "yeni iş", typed: true, error: null, fresh: true } });
      await until(() => one(".talk")?.textContent?.includes("yeni sohbet") || one(".talk")?.textContent?.includes("new conversation"), "the new conversation is named as new");
    },
  },
  phoneMember: {
    what: "A member is written to directly from the status tab, also in a new conversation of theirs",
    async run() {
      computer.status = { jobs: [], members: [{ id: "pixel", name: "Pixel", presence: "off", label: null, lead: false, limited: false }] };
      pixel([says("person", "eski konu"), says("assistant", "tamam")]);
      chat([]);
      one<HTMLButtonElement>('#tabs [data-tab="status"]')!.click();
      if (!(await until(() => one(".row.opens"), "the member"))) return;
      one<HTMLElement>(".row.opens")!.click();
      if (!(await until(() => one("main .msg.assistant") && !one("#composer")!.hidden, "their conversation with a message box"))) return;
      check(one("main h2")?.textContent === "Pixel", "whose");
      check(one<HTMLTextAreaElement>("#message")!.placeholder.includes("Pixel"), `the box says who it goes to: ${one<HTMLTextAreaElement>("#message")!.placeholder}`);
      check(one(".talk")?.textContent?.includes("Kapı işi"), "which conversation it is");
      type("şunu dene");
      await until(() => sent.some((x) => x.url === "/api/member/pixel"), "sent to Pixel");
      check(JSON.stringify(sent.at(-1)!.body) === JSON.stringify({ text: "şunu dene", new: false, pictures: [] }), JSON.stringify(sent.at(-1)!.body));
      check(!sent.some((x) => x.url === "/api/manager"), "not to the manager");
      const fresh = [...document.querySelectorAll<HTMLButtonElement>("main button.link")].find((b) => b.textContent!.includes("Pixel"));
      check(fresh, "a new conversation with Pixel is offered");
      fresh?.click();
      await until(() => one(".card.fresh"), "new conversation armed");
      check(!one(".msg"), "the old conversation is hidden");
      one<HTMLButtonElement>(".card.fresh button")!.click();
      await until(() => one(".msg"), "cancelled: back to the conversation");
      fresh && [...document.querySelectorAll<HTMLButtonElement>("main button.link")].find((b) => b.textContent!.includes("Pixel"))!.click();
      await until(() => one(".card.fresh"), "armed again");
      type("yeni konu");
      await until(() => sent.at(-1)!.body.text === "yeni konu", "sent");
      check(sent.at(-1)!.url === "/api/member/pixel" && sent.at(-1)!.body.new === true, "a new conversation of Pixel's");
      check(fitsWidth(), "fits the screen");
      one<HTMLButtonElement>("main button.link")!.click();
      await until(() => one(".row.opens") && one("#composer")!.hidden, "back to the list, no box");
    },
  },
  phonePictureOut: {
    what: "Pictures are chosen, shown before they go, sent first and then go with the message",
    async run() {
      chat([]);
      if (!(await until(() => !one("#composer")!.hidden, "the box"))) return;
      choose(PNG(), PNG());
      if (!(await until(() => all("#attached img").length === 2, "two previews"))) return;
      one<HTMLButtonElement>("#attached .remove")!.click();
      await until(() => all("#attached img").length === 1, "one removed");
      type("");
      await until(() => sent.some((x) => x.url === "/api/manager"), "a picture alone can be sent");
      const ups = sent.filter((x) => x.url === "/api/upload");
      check(ups.length === 1 && ups[0]!.body.type === "image/png", `uploads: ${JSON.stringify(ups)}`);
      check(JSON.stringify(sent.at(-1)!.body.pictures) === '["p1"]', `with the message: ${JSON.stringify(sent.at(-1)!.body)}`);
      await until(() => one("#attached")!.hidden, "cleared once taken");
      // The computer refuses a file that is not a picture; the message waits.
      choose(new File(["hello"], "a.txt", { type: "text/plain" }));
      type("bu da");
      await until(() => one("main .error"), "why");
      check(one<HTMLTextAreaElement>("#message")!.value === "bu da" && all("#attached img").length === 1, "kept");
      // In the conversation, the picture is shown and where it was put is not.
      chat([says("person", "bak\n[Picture from my phone: C:\\Users\\me\\.crewroom\\remote\\inbox\\ab.png]", { pictures: [{ id: "ab", name: "ab.png" }] })]);
      await until(() => one(".msg.person .pic"), "the picture in the message");
      check(one(".msg.person")!.firstChild!.textContent === "bak", `the text only: ${one(".msg.person")!.firstChild!.textContent}`);
      check(fitsWidth(), "fits the screen");
    },
  },
  phonePairing: {
    what: "A phone that is not paired pairs with the code, and a wrong code says so",
    before: () => (computer.paired = false),
    async run() {
      if (!(await until(() => one("#pairing"), "the pairing screen"))) return;
      check(one("#composer")!.hidden && one("#tabs")!.hidden, "nothing else is offered");
      const code = one<HTMLInputElement>("#pairing input")!;
      code.value = "WRONG";
      one<HTMLButtonElement>("#pairing button")!.click();
      await until(() => one("main .error"), "a wrong code is said");
      one<HTMLInputElement>("#pairing input")!.value = "GOODCODE";
      one<HTMLButtonElement>("#pairing button")!.click();
      await until(() => !one("#pairing") && !one("#tabs")!.hidden, "in");
    },
  },
  phoneStatus: {
    what: "The status tab shows the open jobs and the crew",
    async run() {
      computer.status = { jobs: [{ id: "1", to: "Unity", task: "x".repeat(200), state: "asked" }], members: [{ name: "Priso", lead: false, presence: "waiting", label: null, limited: true }] };
      chat([]);
      if (!(await until(() => !one("#tabs")!.hidden, "the tabs"))) return;
      one<HTMLButtonElement>('#tabs [data-tab="status"]')!.click();
      await until(() => all(".row").length === 2, "a job and a person");
      check(one("#composer")!.hidden, "no message box here");
      check(fitsWidth(), "a long unbroken task wraps");
    },
  },
};

const name = new URLSearchParams(location.search).get("s") ?? "";
const scenario = SCENARIOS[name];
const result = (r: Json) => {
  const pre = document.getElementById("result") ?? document.body.appendChild(Object.assign(document.createElement("pre"), { id: "result", hidden: true }));
  pre.textContent = JSON.stringify(r);
};
if (!scenario) result({ names: Object.keys(SCENARIOS) });
else {
  scenario.before?.();
  window.addEventListener("load", () => {
    void scenario
      .run()
      .catch((e) => problems.push(`threw: ${e}`))
      .then(() => result({ name, what: scenario.what, ok: !problems.length, problems, log: sent.map((s) => `${s.url} ${JSON.stringify(s.body)}`) }));
  });
}
