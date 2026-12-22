// The phone's page: pairs once with the code from the computer, then talks to the manager or to any
// member directly and shows who is doing what. It shows only what the computer reports as done.
"use strict";
const tr = (navigator.language || "").toLowerCase().startsWith("tr");
const T = tr
  ? { pairTitle: "Bu telefonu eşleştir", pairWhy: "Bilgisayarda Crewroom › Ayarlar › Telefondan erişim › Telefon ekle. Oradaki kodu yaz.", pair: "Eşleştir", badCode: "Kod yanlış ya da süresi dolmuş. Bilgisayarda yeni kod al.", offline: "Bilgisayara ulaşılamıyor", updated: "güncel", crew: "Ekip", jobs: "İşler", noJobs: "Açık iş yok.", working: "çalışıyor", waiting: "seni bekliyor", done: "bitirdi", off: "boşta", asked: "Başlat bekliyor", running: "sürüyor", stopping: "duruyor", manager: "Yönetici", limit: "kullanım limitinde", status: "Durum", write: "Yöneticiye yaz…", writeTo: "{n} için yaz…", send: "Gönder", attach: "Resim ekle", remove: "Kaldır", steps: "{n} adım", noManager: "Henüz yönetici yok. Bilgisayarda Crewroom'un ofis ekranından ekle.", empty: "Yöneticiye ne yapılmasını istediğini yaz.", opening: "Bilgisayarda sohbet açılıyor, mesaj yazılıyor…", openingNew: "Bilgisayarda yeni sohbet açılıyor, mesaj yazılıyor…", uploading: "Resimler gönderiliyor…", sent: "Bilgisayarda yazıldı. Sohbette görününce burada da görünecek.", newTalk: "Yeni sohbet başlat", newTalkWith: "{n} ile yeni sohbet başlat", newNext: "Sıradaki mesajın yeni bir sohbet açacak. Eski sohbet bilgisayarda olduğu gibi kalır.", stayHere: "Vazgeç, bu sohbette kal", inTalk: "Sohbet", newOne: "yeni sohbet, henüz mesaj yok", untitled: "adsız sohbet", openHere: "bilgisayarda açık", closedHere: "bilgisayarda kapalı, mesaj yazınca açılır", noTalk: "Henüz sohbet yok. İlk mesajın yeni bir sohbet açar.", pictureCount: "{n} resim", allow: "İzin soruyor", atComputer: "bilgisayardan", start: "Başlat", refuse: "Reddet", wantsStart: "{n} için iş bekliyor", carries: "Var olan sohbetine yazılacak", stop: "Durdur", stopAll: "Hepsini durdur", sure: "Emin misin? Tekrar dokun.", note: "Crewroom yöneticiye iş sonuçlarını bildirdi", back: "‹ Geri", nothing: "Henüz konuşma yok.", ended: "bitti", pinTitle: "PIN", pinOk: "Onayla", cancel: "Vazgeç", done_: "bitti", stuck: "takıldı", errors: { "wrong-pin": "PIN yanlış.", "no-pin": "Önce bilgisayarda bir PIN belirle: Ayarlar › Telefondan erişim.", "question-gone": "O soru artık ekranda değil.", "at-computer": "Bu cevap yalnızca bilgisayardan verilir.", "job-not-waiting": "Bu iş artık beklemiyor.", asking: "Ekranda cevap bekleyen bir soru var, mesaj gönderilmedi.", busy: "Önceki mesaj hâlâ gönderiliyor.", "open-elsewhere": "Bu sohbet bilgisayarda başka bir pencerede açık. Orayı kapat ya da yeni sohbet başlat.", "no-tool": "Bilgisayarda bu sohbeti açacak bir yapay zekâ aracı bulunamadı.", "term-closed": "Sohbet açılır açılmaz kapandı.", "no-manager": "Henüz yönetici yok.", "no-member": "Bu ekip üyesi artık yok.", "not-terminal": "Bu üyenin aracı bilgisayarda terminalde açılamıyor, telefondan yazılamaz.", "picture-gone": "Resim bilgisayara ulaşmadı, tekrar ekle.", "not-a-picture": "Bu dosya bir resim değil.", "too-large": "Resim çok büyük (en fazla 8 MB).", other: "Gönderilemedi: " } }
  : { pairTitle: "Pair this phone", pairWhy: "On the computer: Crewroom › Settings › Phone access › Add a phone. Type the code shown there.", pair: "Pair", badCode: "That code is wrong or has expired. Get a new one on the computer.", offline: "Cannot reach the computer", updated: "up to date", crew: "Crew", jobs: "Jobs", noJobs: "No open jobs.", working: "working", waiting: "waiting for you", done: "done", off: "idle", asked: "waiting for Start", running: "running", stopping: "stopping", manager: "Manager", limit: "at its usage limit", status: "Status", write: "Write to the manager…", writeTo: "Write to {n}…", send: "Send", attach: "Add a picture", remove: "Remove", steps: "{n} steps", noManager: "There is no manager yet. Add one on the office screen in Crewroom on the computer.", empty: "Tell the manager what you want done.", opening: "Opening the conversation on the computer and typing your message…", openingNew: "Opening a new conversation on the computer and typing your message…", uploading: "Sending the pictures…", sent: "Typed on the computer. It shows here once it is in the conversation.", newTalk: "Start a new conversation", newTalkWith: "Start a new conversation with {n}", newNext: "Your next message opens a new conversation. The old one stays on the computer as it is.", stayHere: "Cancel, stay in this conversation", inTalk: "Conversation", newOne: "new conversation, no messages yet", untitled: "untitled conversation", openHere: "open on the computer", closedHere: "closed on the computer, opens when you write", noTalk: "No conversation yet. Your first message opens a new one.", pictureCount: "{n} picture(s)", allow: "Asks for permission", atComputer: "at the computer", start: "Start", refuse: "Decline", wantsStart: "A job for {n} is waiting", carries: "Written into a conversation they already have", stop: "Stop", stopAll: "Stop all", sure: "Sure? Tap again.", note: "Crewroom told the manager how jobs went", back: "‹ Back", nothing: "No conversation yet.", ended: "ended", pinTitle: "PIN", pinOk: "Confirm", cancel: "Cancel", done_: "done", stuck: "stuck", errors: { "wrong-pin": "Wrong PIN.", "no-pin": "Set a PIN on the computer first: Settings › Phone access.", "question-gone": "That question is no longer on the screen.", "at-computer": "That answer is given at the computer only.", "job-not-waiting": "That job is not waiting any more.", asking: "A question is waiting on its screen, so the message was not sent.", busy: "The message before is still being sent.", "open-elsewhere": "This conversation is open in another window on the computer. Close it there or start a new conversation.", "no-tool": "No AI tool on the computer can open this conversation.", "term-closed": "The conversation closed as soon as it opened.", "no-manager": "There is no manager yet.", "no-member": "This crew member is gone.", "not-terminal": "This member's tool cannot be opened in a terminal on the computer, so it cannot be written to from the phone.", "picture-gone": "The picture did not reach the computer. Add it again.", "not-a-picture": "That file is not a picture.", "too-large": "The picture is too large (8 MB at most).", other: "Not sent: " } };

const $ = (id) => document.getElementById(id);
const main = $("main");
const state = $("state");
const composer = $("composer");
const input = $("message");
const tabs = $("tabs");
let tab = "manager";
let timer;
let shown = "";
let newNext = false;
let failed = "";
/** The job whose conversation is being read, on the status tab. */
let watching;
/** The member being talked to directly, on the status tab. */
let talking;
/** Pictures chosen to go with the next message: the file, its preview and, once sent, its id. */
let picked = [];
let uploading = false;
/** Pictures the person has tapped to see larger. */
const big = new Set();

const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
};

const note = (text, bad) => {
  state.textContent = text;
  state.className = bad ? "bad" : "";
};

const why = (code) => T.errors[code] || T.errors.other + code;

function row(title, detail, badge, kind) {
  const r = el("div", "row");
  const body = el("div");
  body.append(el("b", "", title));
  if (detail) body.append(el("small", "", detail));
  r.append(body, el("span", `badge ${kind}`, badge));
  return r;
}

/** A row that opens a job's conversation (to read) or a member's (to write in). */
function opens(r, id, member) {
  r.classList.add("opens");
  r.dataset.id = id;
  r.addEventListener("click", () => {
    if (member) talking = id;
    else watching = id;
    newNext = false;
    pick("status");
  });
  return r;
}

function watchView(s) {
  const top = button(T.back, "link", () => {
    watching = undefined;
    pick("status");
  });
  const out = [top, el("h2", "", s.who)];
  if (s.task) out.push(el("p", "empty said", s.task));
  if (!s.turns.length) out.push(el("p", "empty", T.nothing));
  out.push(...s.turns.map(message), ...s.asks.map(askCard));
  if (failed) out.push(el("p", "error", failed));
  return out;
}

function statusView(s) {
  const out = [el("h2", "", T.jobs)];
  if (!s.jobs.length) out.push(el("p", "empty", T.noJobs));
  for (const j of s.jobs) {
    const r = row(j.to, j.task, (j.state === "done" ? T.done_ : T[j.state]) || j.state, j.state === "running" ? "working" : "waiting");
    if (j.state === "running" || j.state === "stuck") r.append(twice(T.stop, "plain", () => act({ kind: "stop", id: j.id })));
    out.push(opens(r, j.id));
  }
  if (s.jobs.length) out.push(twice(T.stopAll, "plain wide-button", () => act({ kind: "stopAll" })));
  if (failed) out.push(el("p", "error", failed));
  out.push(el("h2", "", T.crew));
  for (const m of s.members) {
    const detail = [m.lead ? T.manager : "", m.limited ? T.limit : "", m.label].filter(Boolean).join(" · ");
    out.push(opens(row(m.name, detail, T[m.presence] || m.presence, m.presence), m.id, true));
  }
  return out;
}

function picture(p) {
  const box = el("button", `pic ${big.has(p.id) ? "big" : ""}`);
  box.type = "button";
  const img = el("img");
  img.alt = p.name;
  img.src = `/api/picture/${p.id}`;
  // The conversation stays at its end when a picture above it takes its height.
  img.addEventListener("load", () => {
    if (main.scrollHeight - main.scrollTop - main.clientHeight < img.height + 80) main.scrollTop = main.scrollHeight;
  });
  img.addEventListener("error", () => box.remove());
  box.append(img);
  if (p.name) box.append(el("small", "", p.name));
  box.addEventListener("click", () => {
    if (box.classList.toggle("big")) big.add(p.id);
    else big.delete(p.id);
  });
  return box;
}

function message(turn) {
  if (turn.role === "note") return el("p", "sysnote", T.note);
  const mine = turn.role !== "assistant";
  // Where a picture from the phone was put is for the AI; the picture itself is shown below.
  const text = mine ? turn.text.replace(/\s*\[(?:Picture from my phone:)[^\]]*\]/g, "").trim() : turn.text;
  const box = el("div", `msg ${mine ? "person" : "assistant"}`, mine ? text : undefined);
  if (!mine) box.append(formatAnswer(turn.text));
  if (turn.pictures?.length) {
    const pics = el("div", "pics");
    pics.append(...turn.pictures.map(picture));
    box.append(pics);
  }
  if (turn.steps) box.append(el("div", "steps", T.steps.replace("{n}", turn.steps)));
  return box;
}

const button = (text, cls, on) => {
  const b = el("button", cls, text);
  b.type = "button";
  b.addEventListener("click", on);
  return b;
};

/** The action waiting for the PIN. */
let pending;
const pinbox = $("pinbox");
const [pinTitle, pinInput, pinOk, pinCancel, pinError] = pinbox.children;
pinTitle.textContent = T.pinTitle;
pinOk.textContent = T.pinOk;
pinCancel.textContent = T.cancel;

function closePin() {
  pending = undefined;
  pinbox.hidden = true;
  pinInput.value = pinError.textContent = "";
}
pinCancel.addEventListener("click", closePin);

const post = (url, body) => fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });

/** Does something on the computer, asking for the PIN when it is needed. */
async function act(what) {
  failed = "";
  try {
    const r = await post("/api/act", what);
    if (r.status === 401) return pairing(false);
    if (r.status === 423) {
      pending = what;
      pinbox.hidden = false;
      pinInput.focus();
      return;
    }
    if (!r.ok) failed = why((await r.json()).error);
  } catch {
    failed = T.offline;
  }
  shown = "";
  await poll();
}

pinbox.addEventListener("submit", async (e) => {
  e.preventDefault();
  try {
    const r = await post("/api/unlock", { pin: pinInput.value });
    if (r.status === 401) {
      closePin();
      return pairing(false);
    }
    if (!r.ok) {
      pinInput.value = "";
      pinError.textContent = why((await r.json()).error);
      return;
    }
    const what = pending;
    closePin();
    if (what) await act(what);
  } catch {
    pinError.textContent = T.offline;
  }
});

/** A button that does its thing on the second tap. */
function twice(text, cls, on) {
  let armed = false;
  const b = button(text, cls, (e) => {
    // Inside a row that opens something on a tap.
    e.stopPropagation();
    if (armed) return on();
    armed = true;
    b.textContent = T.sure;
  });
  return b;
}

/** A tool waiting for permission: answered here by the person, never by an AI. */
function askCard(a) {
  const card = el("div", "card");
  card.append(el("b", "", `${a.who} · ${T.allow}`), el("p", "said", a.lines.join("\n")));
  const list = el("div", "answers");
  a.options.forEach((o, i) => {
    const b = button(o.here ? o.text : `${o.text} (${T.atComputer})`, "answer", () => act({ kind: "answer", id: a.id, option: i }));
    b.disabled = !o.here;
    list.append(b);
  });
  card.append(list);
  return card;
}

function jobCard(j) {
  const card = el("div", "card job");
  card.append(el("b", "", T.wantsStart.replace("{n}", j.to)), el("p", "said", j.task));
  const notes = [j.why, j.carriesOn ? T.carries : "", j.folder].filter(Boolean).join(" · ");
  if (notes) card.append(el("small", "empty", notes));
  const row = el("div", "choices");
  row.append(button(T.start, "go", () => act({ kind: "start", id: j.id })), button(T.refuse, "plain", () => act({ kind: "refuse", id: j.id })));
  card.append(row);
  return card;
}

const when = (iso) => {
  const d = new Date(iso || "");
  return isNaN(d) ? "" : d.toLocaleString(tr ? "tr" : undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
};

/** Which conversation this is, as the computer says: the person always sees where a message goes. */
function talkLine(s) {
  const t = s.talk;
  if (!t) return el("p", "talk", T.noTalk);
  const name = t.new ? T.newOne : t.title || T.untitled;
  return el("p", "talk", [`${T.inTalk}: ${name}`, when(t.started), s.open ? T.openHere : T.closedHere].filter(Boolean).join(" · "));
}

function chatView(s) {
  const out = [];
  if (talking) {
    out.push(
      button(T.back, "link", () => {
        talking = undefined;
        newNext = false;
        pick("status");
      }),
      el("h2", "", s.who || ""),
    );
  }
  if (!s.who) return [...out, el("p", "empty", T.noManager)];
  const opening = s.sending && s.sending.fresh && !s.sending.error && !s.talk;
  if (newNext) {
    // The old conversation is not shown under a new one's heading.
    const card = el("div", "card fresh");
    card.append(el("p", "said", T.newNext), button(T.stayHere, "plain", () => {
      newNext = false;
      shown = "";
      void poll();
    }));
    out.push(card);
  } else {
    if (!opening) out.push(talkLine(s));
    if (!s.turns.length && !s.sending && s.talk && !talking) out.push(el("p", "empty", T.empty));
    out.push(...s.turns.map(message));
  }
  if (s.sending) {
    const mine = el("div", "msg person pending", s.sending.text);
    if (s.sending.pictures) mine.append(el("div", "steps", T.pictureCount.replace("{n}", s.sending.pictures)));
    out.push(mine);
    const said = s.sending.error ? why(s.sending.error) : s.sending.typed ? T.sent : s.sending.fresh ? T.openingNew : T.opening;
    out.push(el("p", s.sending.error ? "error" : "empty", said));
  }
  out.push(...(s.asks || []).map(askCard), ...(s.waiting || []).map(jobCard));
  if (failed) out.push(el("p", "error", failed));
  if (!newNext && s.talk) {
    out.push(button(talking ? T.newTalkWith.replace("{n}", s.who) : T.newTalk, "link", () => {
      newNext = true;
      shown = "";
      void poll();
    }));
  }
  return out;
}

function show(s) {
  // Redrawn only when something changed, so reading is not interrupted.
  const text = JSON.stringify([tab, talking, s, newNext, failed, picked.length, uploading]);
  if (text === shown) return;
  shown = text;
  const chat = tab === "manager" || !!talking;
  // A conversation stays at its newest end unless the person has scrolled up to read.
  const atEnd = main.scrollHeight - main.scrollTop - main.clientHeight < 80 || !main.querySelector(".msg");
  main.replaceChildren(...(chat ? chatView(s) : watching ? watchView(s) : statusView(s)));
  composer.hidden = !chat || !s.who;
  input.placeholder = talking ? T.writeTo.replace("{n}", s.who || "") : T.write;
  drawPicked();
  if ((chat || watching) && atEnd) main.scrollTop = main.scrollHeight;
}

function pick(name) {
  tab = name;
  shown = "";
  for (const b of tabs.children) b.className = b.dataset.tab === tab ? "on" : "";
  composer.hidden = attached.hidden = true;
  main.replaceChildren();
  void poll();
}

function pairing(wrong) {
  shown = "";
  clearTimeout(timer);
  note("", false);
  composer.hidden = tabs.hidden = true;
  attached.hidden = true;
  closePin();
  const form = el("form");
  form.id = "pairing";
  const code = el("input");
  code.maxLength = 12;
  code.autocomplete = "off";
  code.spellcheck = false;
  code.setAttribute("aria-label", T.pairTitle);
  // The code arrives in the address when the QR code was scanned.
  code.value = location.hash.slice(1);
  form.append(el("h2", "", T.pairTitle), el("p", "", T.pairWhy), code, el("button", "", T.pair));
  if (wrong) form.append(el("p", "error", T.badCode));
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    const name = /iPhone|iPad|Android/.exec(navigator.userAgent)?.[0] || "Browser";
    try {
      const r = await fetch("/api/pair", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ code: code.value, name }) });
      history.replaceState(null, "", "/");
      if (r.ok) return void pick("manager");
      pairing(true);
    } catch {
      note(T.offline, true);
    }
  });
  main.replaceChildren(form);
}

async function poll() {
  clearTimeout(timer);
  const asked = tab;
  const seen = watching;
  const to = talking;
  try {
    const r = await fetch(chatUrl() || (seen ? `/api/talk/${encodeURIComponent(seen)}` : "/api/status"));
    if (r.status === 401) return pairing(false);
    if ((seen || to) && r.status === 404) {
      watching = talking = undefined;
      return pick("status");
    }
    if (!r.ok) throw new Error(String(r.status));
    const data = await r.json();
    // The person may have changed tabs while this was on its way.
    if (asked !== tab || seen !== watching || to !== talking) return;
    tabs.hidden = false;
    show(data);
    note(T.updated, false);
  } catch {
    note(T.offline, true);
  }
  clearTimeout(timer);
  timer = setTimeout(poll, tab === "manager" || talking ? 2000 : 3000);
}

/** Where the open conversation is read and written, when one is open. */
function chatUrl() {
  if (tab === "manager") return "/api/manager";
  return talking ? `/api/member/${encodeURIComponent(talking)}` : "";
}

input.placeholder = T.write;
const sendButton = composer.querySelector("button[type=submit]");
sendButton.textContent = T.send;
for (const b of tabs.children) {
  b.textContent = b.dataset.tab === "manager" ? T.manager : T.status;
  b.addEventListener("click", () => {
    watching = talking = undefined;
    newNext = false;
    pick(b.dataset.tab);
  });
}
input.addEventListener("input", () => {
  input.style.height = "auto";
  input.style.height = `${input.scrollHeight}px`;
});
// Pictures from the phone: shown before they go, sent with the next message.
const attached = $("attached");
const chooser = $("chooser");
const attachButton = $("attach");
attachButton.setAttribute("aria-label", T.attach);
attachButton.title = T.attach;
attachButton.addEventListener("click", () => chooser.click());
chooser.addEventListener("change", () => {
  for (const file of chooser.files) if (picked.length < 6) picked.push({ file, url: URL.createObjectURL(file) });
  chooser.value = "";
  drawPicked();
});

function drawPicked() {
  attached.hidden = composer.hidden || !picked.length;
  attached.replaceChildren(
    ...picked.map((p) => {
      const box = el("div", "chosen");
      const img = el("img");
      img.src = p.url;
      img.alt = "";
      box.append(img, button("×", "remove", () => {
        URL.revokeObjectURL(p.url);
        picked = picked.filter((x) => x !== p);
        drawPicked();
      }));
      box.lastChild.setAttribute("aria-label", T.remove);
      return box;
    }),
  );
}

/** A picture small enough to send: kept as it is when it already is, else redrawn smaller as JPEG. */
async function prepared(file) {
  if (file.size <= 3_000_000 && /^image\/(png|jpeg|gif|webp)$/.test(file.type)) return file;
  const image = await createImageBitmap(file);
  const scale = Math.min(1, 2048 / Math.max(image.width, image.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(image.width * scale);
  canvas.height = Math.round(image.height * scale);
  canvas.getContext("2d").drawImage(image, 0, 0, canvas.width, canvas.height);
  return new Promise((done, fail) => canvas.toBlob((b) => (b ? done(b) : fail(new Error("not-a-picture"))), "image/jpeg", 0.88));
}

/** Sends the chosen pictures that have not gone yet; gives their ids, or nothing when one failed. */
async function upload() {
  for (const p of picked) {
    if (p.id) continue;
    let body;
    try {
      body = await prepared(p.file);
    } catch {
      failed = why("not-a-picture");
      return undefined;
    }
    const r = await fetch("/api/upload", { method: "POST", headers: { "Content-Type": body.type || "application/octet-stream" }, body });
    if (r.status === 401) {
      pairing(false);
      return undefined;
    }
    if (!r.ok) {
      failed = why((await r.json()).error);
      return undefined;
    }
    p.id = (await r.json()).id;
  }
  return picked.map((p) => p.id);
}

composer.addEventListener("submit", async (e) => {
  e.preventDefault();
  const text = input.value.trim();
  const url = chatUrl();
  if ((!text && !picked.length) || sendButton.disabled || !url) return;
  sendButton.disabled = attachButton.disabled = true;
  failed = "";
  try {
    uploading = picked.some((p) => !p.id);
    if (uploading) note(T.uploading, false);
    const pictures = await upload();
    uploading = false;
    if (!pictures) return;
    const r = await post(url, { text, new: newNext, pictures });
    if (r.status === 401) return pairing(false);
    // The text and pictures stay unless the computer took them.
    if (r.ok) {
      input.value = "";
      input.style.height = "auto";
      newNext = false;
      for (const p of picked) URL.revokeObjectURL(p.url);
      picked = [];
      drawPicked();
    } else failed = why((await r.json()).error);
  } catch {
    failed = T.offline;
  } finally {
    uploading = false;
    sendButton.disabled = attachButton.disabled = false;
    shown = "";
  }
  await poll();
  main.scrollTop = main.scrollHeight;
});
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && !main.querySelector("#pairing")) void poll();
});
pick("manager");
