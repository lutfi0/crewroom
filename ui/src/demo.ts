import type { MemberView, OfficeState } from "@crewroom/core";
import type { Api, View } from "./app.js";

/** Sample data for opening the page outside the app (design work, screenshots). Nothing real. */
export function demoApi(): Api {
  const now = Date.now();
  const iso = (d: number) => new Date(now - d * 86_400_000).toISOString();
  const ref = (id: string, tool: "claude-code" | "codex", origin: string, label: string, d: number, n: number) => ({ tool, id, label, title: label, origin, startedAt: iso(d), userMessages: n });
  const m = (id: string, name: string, role: string, summary: string, presence: MemberView["activity"]["presence"], sessions: ReturnType<typeof ref>[], tool?: string, origin?: string): MemberView => ({
    id, name, role, summary, confidence: "high", reason: "The same kind of work keeps coming back.", sessions, helpers: 0,
    createdAt: iso(10), updatedAt: iso(1), activity: { presence, tool, origin, label: presence === "off" ? undefined : sessions[0]?.label },
  });
  const members = [
    m("alex", "Alex", "Game Programmer", "Builds menus, controls and the build pipeline for the game.", "working",
      [ref("a1", "claude-code", "cli", "Character controller and network prep", 1, 40), ref("a2", "claude-code", "claude-vscode", "Main menu button sizes", 4, 22)], "claude-code", "cli"),
    m("jamie", "Jamie", "3D Asset Artist", "Makes low-poly props and characters with Blender.", "waiting",
      [ref("b1", "codex", "codex_work_desktop", "Wooden crates for the harbor level", 2, 31)], "codex", "codex_work_desktop"),
    m("sam", "Sam", "App Developer", "Works on a voice dictation app and its website.", "off", [ref("c1", "claude-code", "claude-vscode", "Multi-language UI", 5, 50)]),
    m("riley", "Riley", "Data Analyst", "Cleans exports and builds reports.", "done", [ref("d1", "codex", "codex_exec", "Quarterly numbers", 3, 12)], "codex", "codex_exec"),
    m("morgan", "Morgan", "Web Designer", "Landing pages and brand work.", "off", [ref("e1", "claude-code", "cli", "Pricing page", 6, 9)]),
    m("casey", "Casey", "Researcher", "Reads papers and writes summaries.", "off", [ref("f1", "claude-code", "cli", "Paper notes", 7, 9)]),
    m("quinn", "Quinn", "DevOps", "Deploys and watches servers.", "off", [ref("g1", "claude-code", "cli", "Pipeline", 8, 9)]),
    m("drew", "Drew", "Writer", "Drafts posts and docs.", "off", [ref("h1", "claude-code", "cli", "Blog draft", 9, 9)]),
    m("avery", "Avery", "QA Tester", "Finds bugs and writes test plans.", "working", [ref("i1", "claude-code", "cli", "Regression run", 1, 9)], "claude-code", "cli"),
    m("blake", "Blake", "Audio Designer", "Sound effects and music.", "off", [ref("j1", "claude-code", "cli", "Footsteps", 4, 9)]),
  ];
  members[0]!.profile = { rules: ["Never commit or push.", "Write the failing test first."], notes: "Menus done; networking next.", approvedAt: iso(1) };
  members[1]!.profile = { rules: ["Keep polygon counts low."], notes: "", approvedAt: iso(1) };
  members[5]!.profile = { rules: ["Report every bug with steps."], notes: "", approvedAt: iso(1) };
  members[1]!.helpers = 1;
  // #jobs adds the crew's manager, with a job waiting for the person and one at work.
  const withJobs = location.hash.includes("jobs");
  Object.assign(members[0]!, { usage: { conversations: 4, messages: 96, tokens: 1_840_000, tokensUnknown: 1, models: ["claude-opus-5-5", "claude-sonnet-5-5"] } });
  Object.assign(members[4]!, { idleDays: 6, usage: { conversations: 0, messages: 0, tokensUnknown: 0, models: [] } });
  Object.assign(members[5]!, { idleDays: 9, usage: { conversations: 0, messages: 0, tokensUnknown: 0, models: [] } });
  members[2]!.limit = { tool: "claude-code", sessionId: "c1", at: iso(0), text: "You've hit your session limit · resets 4pm" };
  if (withJobs) members.unshift(Object.assign(m("manager", "Manager", "Crew manager", "Hands out work to the crew, follows it and sums it up for you.", "off", []), { lead: true }));
  const office: OfficeState = {
    members,
    visitors: [
      { key: "codex:new", activity: { presence: "working", tool: "codex", origin: "codex_cli_rs", label: "Fix the exam results PDF" } },
      { key: "codex:new2", activity: { presence: "working", tool: "codex", origin: "codex_cli_rs", label: "Another chat" } },
    ],
    pendingCount: 1,
    updatedAt: new Date(now).toISOString(),
  };
  // Open the page with #rooms to see the office with rooms, and #rooms&visit to watch a visit happen.
  const withRooms = location.hash.includes("rooms");
  // #onboard shows the first-run steps instead of the office.
  const firstRun = location.hash.includes("onboard");
  if (withRooms) for (const [id, room] of [["alex", "game"], ["jamie", "game"], ["avery", "game"], ["drew", "writing"], ["casey", "research"], ["quinn", "research"], ["morgan", "research"]] as const) Object.assign(members.find((x) => x.id === id)!, { room });
  const visit = (d: number, from: string, room: string, more: object) => ({ at: iso(d), from, room, ...more });
  const view: View = {
    rooms: withRooms ? [{ id: "game", name: "Game Studio" }, { id: "writing", name: "Writing", locked: true }, { id: "research", name: "Research" }] : [],
    visits: withRooms ? [visit(0.2, "drew", "game", { fromRoom: "writing", query: "harbor level story", found: ["claude-code:a1"], why: "The blog post needs the level's name." }), visit(0.1, "riley", "game", { read: "codex:b1" })] : [],
    jobs: withJobs
      ? [
          { id: "j2", at: iso(0.3), from: "manager", to: "avery", task: "Run the regression suite on the new menu build and list every failing case with steps to reproduce.", state: "running", key: "claude-code:i1", updated: iso(0.2) },
          { id: "j1", at: iso(0.01), from: "manager", to: "jamie", task: "Make three low-poly wooden crates for the harbor level: small, medium and large, under 300 triangles each. Export them as FBX into Assets/Props/Harbor and say which file is which.", why: "The harbor level needs props before the playtest.", folder: "D:\\Games\\Harbor", state: "asked", updated: iso(0.01) },
        ]
      : [],
    version: "demo",
    ready: !location.search.includes("loading"),
    onboarded: !firstRun,
    lang: navigator.language.startsWith("tr") ? "tr" : "en",
    office,
    found: [{ tool: "claude-code", conversations: 27, first: iso(25) }, { tool: "codex", conversations: 13, first: iso(20) }, { tool: "antigravity", conversations: 6, first: iso(9) }],
    settings: { uiLanguage: "auto", aiSource: "subscription", aiTool: "", autoPlace: true, autoStart: true, archive: true, vaultPath: "", companyName: /[#&]company=([^&]+)/.exec(decodeURIComponent(location.hash))?.[1] ?? "", notify: true, updates: true, onboarded: true, connected: location.hash === "#connected", seen: {}, appearance: "system", theme: /[#&]theme=([a-z]+)/.exec(location.hash)?.[1] ?? "classic", themeCustom: {} },
    tools: [{ id: "claude", label: "Claude Code", canStart: true, kind: "cli" as const }, { id: "codex", label: "Codex", canStart: true, kind: "cli" as const }],
    missing: [],
    toolNames: { claude: "Claude Code" },
    traits: [],
    maxTraits: 2,
    agentTools: ["claude", "codex"],
    agentCapable: ["claude", "codex", "kimi", "agy"],
    installed: {},
    ai: ["claude-code", "codex"],
    aiFound: ["claude-code", "codex", "antigravity"],
    leftOut: 2,
    recent: [{ key: "codex:b1", label: "Wooden crates for the harbor level", tool: "codex", memberId: "jamie", memberName: "Jamie", placedBy: "ai", placedAt: iso(0) }],
    health: { crewSkipped: 0, tools: location.hash === "#health" ? [{ tool: "Cursor", kind: "failed", detail: "database is locked" }, { tool: "Goose", kind: "vanished", count: 12 }] : [], mcp: location.hash === "#connected" ? { at: iso(0), server: { ok: true, tools: 4, members: 10, ms: 38 }, tools: [{ tool: "claude", registered: true, current: true }, { tool: "codex", registered: true, current: false }, { tool: "agy", registered: false, current: false }] } : null },
  };
  const rows = [
    ...members.flatMap((mb) => mb.sessions.map((s) => ({ key: `${s.tool}:${s.id}`, tool: s.tool, memberId: mb.id, title: s.label, folder: "harbor-game", origin: s.origin, startedAt: s.startedAt, lastAt: s.startedAt, userMessages: s.userMessages, assistantMessages: s.userMessages * 3, tokens: s.tool === "claude-code" ? s.userMessages * 21_000 : null, models: s.tool === "claude-code" ? ["claude-opus-5-5"] : [], stamp: "1", state: mb.activity.presence as string, recent: mb.activity.presence === "off" && s.startedAt > iso(4.5) }))),
    { key: "codex:new", tool: "codex", memberId: null, title: "Fix the exam results PDF", folder: null, origin: "codex_cli_rs", startedAt: iso(0), lastAt: iso(0), userMessages: 2, assistantMessages: 5, tokens: null, models: [], stamp: "1", recent: true },
  ].sort((a, b) => (b.lastAt ?? "").localeCompare(a.lastAt ?? ""));
  members[0]!.activity.sessionId = "a1";
  const talk = [
    { role: "person", text: "The character slides after I let go of the stick. Can you make it stop faster?" },
    { role: "assistant", text: "The slide comes from the friction value in `PlayerMotor`. I raised it and added a short stop curve:\n\n```csharp\nvelocity = Vector3.MoveTowards(velocity, Vector3.zero, stopRate * Time.deltaTime);\n```\n\n## What changed\n- **stopRate** is now 40 (was 12)\n- The curve only runs on the ground, so jumps feel the same" },
    { role: "person", text: "Better. Now prepare the same thing for the network version." },
    { role: "assistant", text: "", steps: [{ name: "Read", what: "~/harbor-game/PlayerMotor.cs", path: "C:/harbor-game/PlayerMotor.cs" }, { name: "Edit", what: "~/harbor-game/NetMotor.cs" }, { name: "Bash", what: "dotnet test" }] },
    { role: "assistant", text: "Done. The server applies the same stop curve and the client predicts it, so both agree. Do you want me to run the play test?" },
  ];
  const no = async (): Promise<never> => {
    throw new Error("Demo mode: open Crewroom as an app to do this.");
  };
  return {
    get: async () => view,
    remoteGet: async () => ({ config: { enabled: true, keepAwake: true, onlyOnPower: false }, needsLogin: false, needsHttps: false, url: "https://crewroom.example.ts.net", error: null, awake: true, devices: [{ id: "d1", name: "iPhone", added: now, seen: now }], hasPin: false }),
    remoteSet: no, remotePair: no, remoteRevoke: no, remoteOpen: no, remoteSetPin: no,
    onboardBuild: async () => ({ members: 12, mode: "ai" }), onboardFinish: no, sort: no, updateMember: no, mergeMember: no, removeMember: no, moveSession: no, openSite: no, openLink: no, hideSession: no, connect: no, connectTest: no, ack: no, deskAck: async (keys: string[]) => { for (const r of rows as { key: string; state?: string; recent?: boolean }[]) if (keys.includes(r.key)) { r.recent = false; if (r.state !== "working") r.state = "off"; } }, peek: no, openSession: no,
    leadAdd: no, jobStart: no, jobRefuse: no, jobStop: no,
    open: no, start: no, startHandoff: no, rulesSave: no, rulesRemove: no, setTool: no, setPersona: no, setFolders: no, workFolders: async () => [], setWorkFolders: no, addRoom: no, renameRoom: no, removeRoom: no, lockRoom: no, seatMember: no, saveFloor: no, roomNotes: no, folders: async () => [], suggestTool: async () => "claude", setSettings: no, reset: no, openData: no, updateInstall: no, openArchive: no, openObsidian: no, addMember: async () => ({ id: "demo" }), moveMember: no, previewBuild: async () => ({ folders: [], losing: [], sessions: [] }), buildOffice: no, addOffice: async () => ({ officeId: "demo" }), switchOffice: no, renameOffice: no, openOffice: no, removeOffice: no,
    handoff: async () => ({ path: "demo.md", title: "Finish the character controller", note: "## Goal\nDemo note.", fromTool: "claude-code" }),
    rulesDraft: async () => ({ rules: ["Never commit or push."], notes: "Demo." }),
    deskList: async () => rows,
    deskRead: async (key) => ({ key, stamp: "1", total: talk.length, from: 0, turns: talk }),
    deskPicture: async () => null,
    current: no,
    deskReveal: no,
    term: { open: no, write: no, resize: no, close: no, onData: () => undefined, onExit: () => undefined, onMoved: () => undefined },
    termNew: no,
    onClose: () => undefined,
    onUpdate: (fn) => {
      // #jobs&start: the waiting job starts, and the manager carries it to Jamie's desk.
      if (withJobs && location.hash.includes("start")) {
        setTimeout(() => {
          view.jobs = (view.jobs ?? []).map((j) => (j.id === "j1" ? { ...j, state: "running", key: "claude-code:new" } : j));
          fn({ ...view });
        }, 2500);
      }
      if (!location.hash.includes("visit")) return;
      const go = (from: string | undefined, room: string, more: object) => {
        view.visits = [...(view.visits ?? []), { at: new Date().toISOString(), from, room, ...more }];
        fn({ ...view });
      };
      setTimeout(() => go("drew", "game", { fromRoom: "writing", query: "harbor crates" }), 2500);
      setTimeout(() => go("sam", "writing", { read: "claude-code:h1" }), 4500);
      // A question: Riley walks to Jamie's desk, Jamie works on it, and the answer comes half a minute later.
      const ask = { id: "demo-ask", to: "jamie", ask: "How many crates does the harbor level need?", why: "For the quarterly numbers." };
      setTimeout(() => go("riley", "game", ask), 6500);
      setTimeout(() => go("riley", "game", { ...ask, answer: "Twelve wooden crates, in three sizes.", found: ["codex:b1"] }), 22_000);
    },
    onSelect: () => undefined,
  };
}
