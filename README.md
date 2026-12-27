<p align="center">
  <img src="docs/images/banner.png" alt="Crewroom: all your AI tools, one crew, one pixel-art office" width="100%" />
</p>

# Crewroom

**See everything your AI tools are doing for you, as a small team working in a pixel-art office.**

If you use AI assistants such as Claude Code, Codex, Cursor or Copilot, your conversations end up
scattered: some in a terminal, some in an editor, some in a desktop app. It gets hard to remember
which one was doing what, which one is waiting for your answer, and where you left off yesterday.

Crewroom gathers them in one place. Each recurring job you do with AI becomes a **crew member**
with a name and a role ("Alex, Game Programmer"). You open the office and see at a glance who is
working, who needs you and who is done.

![The office: crew members at their desks and the manager in its corner, with today's list on the right](docs/images/office.jpg)

> Status: early version. Made for Windows; each release also has a Mac build, which is unsigned and
> does not update itself yet. Phone access works on Windows only for now.

## Install

1. Open the [latest release](https://github.com/lutfi0/crewroom/releases/latest) and download the
   file that ends in `x64-setup.exe`.
2. Run it. Windows may show a blue "Windows protected your PC" box, because the installer is not
   signed with a paid Microsoft certificate: click **More info**, then **Run anyway**.
3. Crewroom opens when the installer finishes. Later versions arrive by themselves: Crewroom tells
   you when one is out and installs it when you press **Update now**. To look right away, press
   **Check for updates now** in Settings.

On a Mac, download the file that ends in `.dmg` from the same page, drag Crewroom to Applications,
then right-click it and choose **Open** the first time (it is not signed with an Apple developer
account). See [macOS](#macos).

## What you see

| In the office | What it means |
|---|---|
| Sitting at the desk, typing | The AI is working on this job right now |
| Standing and waving, with a **!** | The AI asked you something and is waiting for your answer |
| At the desk with a **✓** | The AI finished and reported back |
| On the couch in the break room | Nothing is running for this job |

## How to use it

The first start takes three short steps:

1. **See what it found.** Crewroom lists every AI tool on your computer and how many conversations
   each holds, from all of them at once. Nothing is sent anywhere at this step. You can also give
   your office a name (your company or studio).
2. **Sort your conversations into jobs.** Pick how:
   - **With one of your AIs** (recommended). If you have several, you choose which one: Claude
     Code, Codex, Antigravity or Kimi Code. It reads titles and short excerpts and runs on your own
     account and plan; nothing else is sent.
   - **By project folder**, if you would rather send nothing at all.

   <img src="docs/images/onboarding-sort.jpg" alt="Step 2: sort with one of your AIs, or by project folder" width="600" />

3. **Check your crew.** Each job is now a crew member. They start as **freelancers**: a freelancer
   gathers one job's conversations from every tool, whichever AI you used for it. Rename people,
   merge two that are really the same job, or remove one. Below the crew you can **connect**
   (recommended): your chats in Claude Code, Codex and Antigravity can then read what was decided in
   the same job's other chats, in any of these tools. You can skip this and connect later in
   Settings.

   <img src="docs/images/onboarding-crew.jpg" alt="Step 3: your crew of freelancers, each with a role and its conversations" width="600" />

Then you are in the office. When someone waves, click them and press **Continue** to go straight
back to that conversation, in the tool where it lives. Crewroom keeps the office up to date by
itself while you work as usual, and places new conversations with the right person.

Later, you can make a freelancer an **agent**: you pick one AI for it, and it works there by its
own rules (see [Agents](#agents)).

## What else it can do

**Read and continue any conversation from one list.** The Desk shows every conversation grouped by
person. Open one to read it as a chat, write an answer, or carry it on in its own terminal. When the
AI asks whether it may run or change something, you answer in the chat with one click. Keep several
conversations open as tabs, pin the ones you come back to, move a terminal to a window of its own for
a second screen, and press Ctrl+K to find any conversation, person or action. A new conversation
starts from one small window where who it is for, the AI tool and the folder are already picked, and
any conversation can be carried on in Windows Terminal when you would rather work outside the app.

![The desk: every conversation in one list, with one open as a chat](docs/images/desk.jpg)

**Give a crew member standing rules.** Click a person to see their card. Crewroom can read their
past conversations and draft the rules you kept repeating ("keep polygon counts low"); for someone
you just added, with no conversations yet, you write them yourself. Approve
them and the member becomes an **agent**: a real agent of the AI you pick, that follows those
rules every time.

![A crew member's card with role, current state, rules and character](docs/images/member.jpg)

**And also:**

- **Keeps going when a tool runs out of quota.** A job can be handed over to another AI tool with a
  short note on where it stopped.
- **Rooms.** Seat people who work together in a room: their AIs can search each other's
  conversations. Other rooms are open too: an AI that needs something from one reads it, or asks a
  colleague at their desk, and you watch the trip. **Lock** a room to keep it to its own people: no
  AI outside it can look in or ask anyone in it. (Rooms you had before this changed come locked.)
- **More than one office.** Run a second company from the same window. A new office starts empty, takes people along from another one, gets them added by hand, or is built from the history of the folders you pick. Each office is closed to the others until you open it.
- **Arrange the office.** Drag desks and furniture where you want them, right-click a desk to turn it, drag it into a room to seat its owner there. **Edit office** draws the building itself: any shape, rooms and doors, floors, walls and windows, and more furniture.
- **A manager.** Add one manager above the crew and tell it what needs doing; it hands each task to
  the right person. It sits in its own corner of the office, next to a board of the jobs it handed
  out. The job opens as a conversation on your desk, in that colleague's own AI tool, or
  carries on one they already have, and that tool still asks you what it always asks. When the job
  is done or stuck, the manager is told and takes the next step. If you would rather press **Start**
  on every job yourself, turn that on in Settings.
- **From your phone** (Windows). Talk to the manager or write to any crew member directly, in their
  current conversation or a new one, send pictures along, answer permission questions and see what
  everyone is doing, while the computer at home does the work. See [Phone access](#phone-access).
- **Tells you when you are needed.** A notification appears when an AI is waiting for your answer.
- **Keeps your history.** Some tools delete old conversations. Crewroom saves its own readable copy
  as plain notes, one per conversation, that you can open in any notes app.
- **Speaks English and Turkish**, and comes with many office themes.

## Phone access

Off until you turn it on in **Settings**. It uses [Tailscale](https://tailscale.com), a private
network between your own devices; you need a free Tailscale account and its app on the phone, not on
the computer (Crewroom carries its own).

1. In Settings, open **Phone access** and turn it on. Press the button it shows to sign in to
   Tailscale, and switch on MagicDNS and HTTPS certificates when it asks.
2. Choose a **PIN** there. The phone asks for it before it allows or starts anything.
3. Press **Add a phone** and scan the code with the phone, with its Tailscale app on. The page opens
   in the phone's browser; "Add to Home Screen" gives it an icon.

![The phone: the manager's conversation with a job waiting, the crew, and a member written to directly](docs/images/phone.jpg)

On the phone, the **Manager** tab is your conversation with the manager. The **Status** tab lists the
open jobs and the crew: tap a job to read what it is doing, or tap a crew member to write to them
directly. Each conversation says at the top which one it is and whether it is open on the computer;
**Start a new conversation** sends your next message to a new one instead, and the old one stays as it
is. A message is shown as typed on the computer only once it is, and in the conversation only once the
AI tool has it. Add pictures with the picture button next to the message box; the AI is told where
each one is saved and opens it from there.

The computer must stay on with Crewroom open; Crewroom can keep it from sleeping while phone access
is on. Only your own Tailscale sign-in reaches the page (it is never published to the internet), a
phone is paired with a code that works once, answers that would stop a tool from asking again can
only be given at the computer, and you can remove a phone at any time.

## Is it private?

- Crewroom runs on your computer. It has no account, no server and no sign-in of its own.
- Phone access is off unless you turn it on. Then your own phone reaches your own computer over your
  Tailscale network.
- It only **reads** what your AI tools already saved on your disk, and never opens files that may
  hold passwords or keys.
- The only time anything leaves Crewroom is when you ask it to sort conversations: a short,
  cleaned-up summary goes to **your own** AI tool, on your own plan. You can also skip that and
  group by folder, which sends nothing.
- A few times a day it asks GitHub whether a newer Crewroom exists. Nothing about you or your
  conversations is sent with that question, and you can turn it off in Settings.

The exact details are in [Privacy](#privacy) below.

---

# Technical details

Everything below is the detailed reference: which files are read, how staffing and agents work,
how to build the app and how to use the command line.

## What it reads today

| Tool | Where | Notes |
|---|---|---|
| Claude Code (terminal, VS Code, desktop Code tab) | `~/.claude/projects`, `~/.claude/sessions` | Live status comes from per-process files that are not a documented interface |
| Codex (CLI, VS Code, ChatGPT desktop) | `~/.codex/sessions`, `~/.codex/archived_sessions` | Automatic approval reviewers are filtered out |
| Antigravity (IDE and `agy` command line) | `~/.gemini/antigravity/conversation_summaries.db`, `~/.gemini/antigravity-cli/conversation_summaries.db` | Titles, folders, agent names and typed text only; the transcripts themselves are never opened |
| Kimi Code (and older Kimi CLI) | `~/.kimi-code/sessions`, `~/.kimi/sessions` | The credentials folder is outside these and never read |
| ZCode (GLM) | `~/.zcode/cli/db/db.sqlite` | Text the app adds by itself is skipped; running turns show as working |
| Gemini CLI | `~/.gemini/tmp/<project>/chats` | Only the chat files; the sign-in files next to them are never opened |
| Qwen Code | `~/.qwen/projects` | From the source's documented layout; not yet checked on a real install |
| GitHub Copilot CLI | `~/.copilot/session-state` | Quota errors show as a usage limit |
| Cline, Roo Code (VS Code and forks, Cline CLI) | the extension's `tasks` folder, `~/.cline/data/sessions` | The Cline CLI format is checked on real data; classic tasks and Roo Code follow the documentation |
| Cursor (IDE and `cursor-agent`) | Cursor's `state.vscdb` and `~/.cursor/chats` | Only chat entries are selected, never the sign-in entries; not yet checked on a real install |
| OpenCode | `~/.local/share/opencode` | Reads `opencode*.db` and `storage/` only; not yet checked on a real install |
| Goose | its `sessions` folder (`sessions.db` or the older `.jsonl` files) | Not yet checked on a real install |
| Amp | `~/.local/share/amp/threads` | Only if Amp keeps threads on this computer; not yet checked on a real install |
| MiniMax Code (`mcode`) | `~/.minimax/v2/sqlite` | From the open-source code; not yet checked on a real install |
| MiMo Code (Xiaomi) | `mimocode` data folder (`mimocode.db`) | A fork of OpenCode; not yet checked on a real install |
| Grok Build (xAI) | `~/.grok/sessions` | From xAI's docs and source; not yet checked on a real install |
| Hermes Agent | `~/.hermes/state.db` | Not yet checked on a real install |
| OpenClaw | `~/.openclaw/agents/<agent>/sessions` | Older JSONL transcripts only; the newer SQLite store is not documented, so it is not read |
| Windsurf | Cascade's `cascade` folder in its global storage | Only the JSON layout one source describes; Windsurf may keep chats in files Crewroom cannot read |
| Muse Code (Meta) | not read yet | Meta has not documented the log format |

The tools marked "not yet checked on a real install" were written from their documentation and source
code, because they are not installed on the machine Crewroom was built on. If one of them shows nothing or
odd counts for you, please tell us. Aider, Crush and Kiro are not supported yet.

Conversations Crewroom itself starts through a tool (staffing, handoff notes) begin with `[crewroom]`
and are never shown as crew.

## Staffing

Crewroom asks your own AI tools to sort your conversations into crew members (only Claude Code, Codex, Antigravity and Kimi Code can do that), trying Claude Code,
then Codex, then Antigravity, then Kimi Code, whichever are installed. If none is installed or all
of them fail (for example every quota is used up), it groups conversations by project folder
instead, without sending anything anywhere.

New conversations are placed by themselves while the app runs ("Auto-place", on by default once
you have a crew). A conversation started as an agent joins that agent, read from the tool's own
records. A new chat in a project folder that only one member works in joins that member at once;
an agent only ever takes chats from its own AI. You can also assign **work folders** to any member
(their page, "Work folders"): every conversation opened in one of those folders or inside it, in any
tool, joins that member and starts with that member's context (the start-up hook and `crew_context`
use it). The most specific folder wins; nothing is written into the folder. Other new chats are placed by AI in one batch once
they have been quiet for two minutes, at most every ten minutes.

## Agents

Turning a freelancer into an agent binds it to one AI. Crewroom installs it in that AI's own agents
folder, the place where you would write an agent yourself, so it shows up there in every project:
under `/agents`, and any conversation in that AI can call it for a task. Only that AI gets it; the
others never see it. Crewroom only writes and removes files carrying its own mark, and never
overwrites an agent of yours with the same name (the agent then runs from `~/.crewroom` instead).
Sending an agent back to freelance, or removing it, takes it out again.

| AI | Installed as | Starting a conversation as the agent | How its conversations are recognised |
|---|---|---|---|
| Claude Code | `~/.claude/agents/<id>.md` | `claude --agent <id>` | `agentSetting` in the transcript |
| Codex | `~/.codex/agents/<id>.toml` (called as a helper) | From Crewroom: `codex -c developer_instructions=…` | The developer message in the transcript |
| Antigravity | `~/.gemini/config/agents/<id>/agent.md` | `agy --agent <id>` | The agent name in the summary database |
| Kimi Code | `~/.kimi-code/agents/<id>.md` | `kimi --agent <id>` | The agent profile Kimi records |

A conversation started as the agent joins it in Crewroom, whether it was started from Crewroom or
typed in a terminal. When another conversation calls the agent as a helper, that work stays part of
the calling conversation.

Continuing an agent's conversation resumes it as that agent. A conversation from before it became an
agent, or one that saw an older version of its rules, is told to read the current brief as it
reopens. Conversations it had in other AIs stay in its history, marked as from before. Optionally,
an agent can be written into its project folders (`CLAUDE.md` for Claude Code, `AGENTS.md` for the
others), between Crewroom's own markers; a plain chat opened there in that AI then works by the
agent's rules and joins it.

## Archive

Claude Code deletes transcripts after 30 days by default and Codex prunes old ones too. Crewroom keeps
its own copy in `~/.crewroom/archive`: one Markdown file per conversation (what you typed and what
the assistant answered, redacted; tool calls left out), a page per crew member linking their
conversations, and a README listing the crew. Files stay after a tool deletes the original. The folder is a plain Markdown vault that works with or
without Obsidian: `daily/` has one note per day (what each member worked on, with links), `notes/` has one
page per member that is yours (decisions, conventions; Crewroom creates it once and never overwrites it, and
`crew_context` passes what you wrote to your AI tools), and `crew/` has the member pages. A new install puts the
vault in `Documents\Crewroom`; an existing one stays in `~/.crewroom/archive`. Change it with the `vaultPath`
setting (Settings, "Notes folder"); the app and the MCP server both follow it. "Open in Obsidian" opens it there
when Obsidian knows the folder as a vault, and in the file manager otherwise. The app
refreshes the archive every few minutes ("Archive", on by default); `crewroom archive`
does it from the command line.

## Privacy

- Read-only. Crewroom never writes to these folders. The one exception is the agents folder of the
  AI an agent is hired into (see [Agents](#agents)), and there only files it wrote itself.
- It reads only the folders listed above. Tool config folders are outside them.
- Files that may hold credentials (`*credential*`, `auth.json`, `*.key`, `*.pem`, `.env*`,
  anything with `secret` or `cookie` in the name) are never opened, even inside those folders.
- Prompt excerpts are redacted (keys, tokens, email addresses, your home folder) before they
  leave the reader.
- `scan` sends nothing anywhere. `--files` lists every file a scan opened.
- The desktop app looks for a newer version by fetching `latest.json` from this repository's latest
  GitHub release, 30 seconds after it starts and every six hours after that (Settings, "Look for
  new versions of Crewroom", on by default). The request carries nothing from your data. A newer
  version is only offered; it is downloaded when you press "Update now", and installed only if its
  signature matches the public key built into the app.
- `staff` sends a short digest of your sessions (titles, redacted prompt excerpts, folder names
  without paths, tool counts, dates) to your own AI tool (Claude Code, Codex, Antigravity or Kimi Code), which runs
  on your own plan. Crewroom never reads or stores your sign-in. The model runs with no tools and no MCP
  servers. `staff --dry-run` prints exactly what would be sent.
- Crewroom writes only to its own folder, `~/.crewroom` (or `CREWROOM_HOME`), its agents' files in
  their own AI's agents folder, and, only for the
  project folders you tick for an agent, its own marked section of `CLAUDE.md` or `AGENTS.md` (in a
  git repository those files are added to `.gitignore`).
- "Connect conversations" also changes your AI tools' own settings, and "Disconnect" undoes every
  one of these. It registers the `crewroom` MCP server, which reads and writes down only two things: visits,
  and the manager's job requests and workers' reports. The app starts a job at once, or waits for your
  Start when you have asked for that. The setup adds the rule `mcp__crewroom`
  to Claude Code's `permissions.allow` (and approves the five tools that only look or report in Codex's `config.toml`) so
  they run without asking each time, and adds one block, between `<!-- crewroom:start -->` and
  `<!-- crewroom:end -->`, to Claude Code's user-level `~/.claude/CLAUDE.md` and Codex's
  `~/.codex/AGENTS.md`. That block tells the AI to read its job's context first, to stay in that
  job, to look at other conversations only when needed, and to say so when it saves to memory. The
  server sends the same text to tools that have no such file. Your own lines in those files are
  never touched; edits inside the block are overwritten the next time Crewroom starts. For Claude
  Code it also adds a `SessionStart` hook to `~/.claude/settings.json` that runs
  `crewroom-mcp session-start`, so each new conversation begins with its job's context (rules,
  recent conversations) before the model does anything. The hook only reads, finishes in
  milliseconds, and adds nothing when the conversation cannot be placed or there is no crew yet.
  The same hook is added to the other tools that have one, only when they are installed: Codex
  (`~/.codex/hooks.json`; Codex asks you to review a new hook once, with `/hooks`), Copilot CLI
  (its own file, `~/.copilot/hooks/crewroom.json`), Kimi Code (one `[[hooks]]` rule between two
  `# crewroom:` comment lines in an existing `~/.kimi-code/config.toml`) and Antigravity (an entry
  named `crewroom` in `~/.gemini/config/hooks.json`). If the helper's path has spaces, the tools
  whose shell is not known are left without a hook rather than given a command that might not run.

- **Phone access** (off by default): the helper `crewroom-remote` joins your Tailscale network as
  `crewroom` and passes requests from your own sign-in to a server that listens on this computer only.
  Tailscale's service sees which devices connect; the page's traffic is encrypted between your devices.
  A paired phone can read the manager's conversation, the jobs' conversations and each member's latest
  conversation, write to the manager or to any member (in their current conversation or a new one),
  send pictures along, answer permission questions and start or stop jobs; answering and starting need
  the PIN. Pictures from the phone are kept only when they are PNG, JPEG, GIF or WebP files of 8 MB at
  most, in `~/.crewroom/remote/inbox` for two weeks, and the message tells the AI where each one is.
  What the phone does is written to `~/.crewroom/remote.jsonl`; only hashes of phone keys and of the
  PIN are stored.

## The app

The interface speaks plain Turkish or English (it follows the computer's language; change it in
Settings) and avoids developer words.

- **Welcome steps:** shows which AI tools and how many conversations were found (nothing is sent),
  sorts them into jobs with your own AI tool or by project folder, then lets you check the crew:
  rename, merge two people, or remove one.
- **The office:** everyone works on one open floor, the common area, agents first. A room you open is a walled box with its own carpet; the people you seat in it share their work, and an AI that needs something from another room walks there to look it up. An AI can also walk to a colleague's desk and ask them a question: one of your own AI tools then really runs as that colleague, with their rules, notes and conversations, and you watch them work on the answer. The manager has a desk in a corner of the common area, with a board of its jobs. Members with nothing running rest in the break room.
- **The desk:** every conversation in one list, grouped by person. Read one as a chat or carry it on
  in its real terminal; move it to another person from its ⋯ menu, and sort the ones that belong to
  nobody with one button. Someone's card opens over the list, without leaving it.
- **Today:** who is waiting for you (with a Windows notification), who is working, who ran out of
  quota, new conversations that belong to nobody yet, and recently sorted ones you can move with one
  click.
- **Continue:** brings an open conversation's window (or Windows Terminal tab) to the front, or
  resumes it in a terminal when it is closed (Windows Terminal when it is installed). One running at
  the desk can be moved out to Windows Terminal from its ⋯ menu; it picks up where it stopped.
- **New conversation:** from the desk or the office, one window asks who it is for, which AI tool and which folder, with the
  usual choices already picked; terminal tools start in a clean terminal at the desk. Conversations
  started this way belong to that member for sure.
- **Usage limits:** when Claude Code or Codex hits its limit, the member shows it. A freelancer can
  continue in another tool with a handover note; an agent waits for its own AI.
- **Agents:** Crewroom reads a member's past conversations and drafts the rules you kept asking
  for. You check them, pick the AI and optionally a character (up to two traits). The member then
  becomes a real agent of that AI (see "Agents" above).

### Build it yourself

Crewroom is written in Rust. The desktop app is built with [Tauri 2](https://tauri.app) (a small
native shell around the system WebView; the installer is a few MB). The pixel office itself is
drawn by web code in `ui/`.

```bash
# Needs Rust stable; Node.js 20+ is used only to bundle the interface, Go for the phone access helper
npm --prefix ui install
npm --prefix ui run build
cargo build --release -p crewroom-app -p crewroom-mcp   # target/release/Crewroom.exe
(cd remote && go build -o ../target/release/crewroom-remote.exe .)
cargo tauri build --config src-tauri/tauri.bundle.conf.json --bundles nsis   # Windows installer
```

### macOS

The Mac app is built on a Mac (or on GitHub's Mac machines, see `.github/workflows/mac.yml`):

```bash
bash scripts/build-mac.sh    # one app for Apple Silicon and Intel; the .dmg ends up in target/universal-apple-darwin/release/bundle/dmg/
```

It is not signed with an Apple developer account, so the first time: open the `.dmg`, drag Crewroom to
Applications, then right-click it and choose Open (or run `xattr -dr com.apple.quarantine /Applications/Crewroom.app`).

## Command line

```bash
cargo run -p crewroom-cli -- scan                # what Crewroom can see
cargo run -p crewroom-cli -- staff               # turn your sessions into crew members
cargo run -p crewroom-cli -- crew                # show the saved crew
cargo run -p crewroom-cli -- office              # who is working right now
cargo run -p crewroom-cli -- handoff <id>        # write a shift note for a member
cargo run -p crewroom-cli -- archive             # refresh the archive now
```

The binary is called `crewroom-cli` (`target/release/crewroom-cli.exe` after a release build).

Scan options: `--all` (include subagents and reviewers), `--files`, `--json`.
Staff options: `--dry-run`, `--no-save`, `--reset`, `--lang <language>`.

Running `staff` again later only sends sessions the crew has not seen yet. New work joins existing
members, and names or roles you edited in `crew.json` are kept.

## Layout

| Path | What |
|---|---|
| `crates/core` | `crewroom-core`: history readers, staffing, agents, handoff, archive, office state, MCP tools |
| `crates/mcp` | `crewroom-mcp`: the MCP server (stdio) that lets a chat read the same member's other chats, and lets the manager ask for work |
| `crates/cli` | `crewroom-cli`: the command line |
| `remote` | `crewroom-remote`: the Go helper that puts the phone page on your Tailscale network |
| `src-tauri` | `crewroom-app`: the desktop app (commands, scan loop, notifications) |
| `ui` | The pixel-office interface (TypeScript, bundled with esbuild into `ui/dist`) |

## Releases and updates

Installed copies update themselves from GitHub Releases (Windows; the Mac build does not update
itself yet). To publish a version:

1. Set the same version number in `Cargo.toml`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`,
   `ui/package.json` and `ui/package-lock.json` (Cargo updates `Cargo.lock` on the next build).
2. Push a tag with that number, for example `git tag v0.7.0 && git push origin v0.7.0`.
3. `.github/workflows/release.yml` builds the signed installer and drafts a release holding it and
   `latest.json`; `.github/workflows/mac.yml` adds the Mac `.dmg` to it. Publish the draft; from then
   on installed copies offer the update.

The installer is signed with a key whose public half is in `src-tauri/tauri.conf.json`. The private
half is not in this repository: the workflow reads it from the repository secret
`TAURI_SIGNING_PRIVATE_KEY`. A fork that publishes its own builds needs its own key
(`cargo tauri signer generate`), its own public key in `tauri.conf.json` and its own release address
there. Building without the key works as before; only `tauri.release.conf.json` asks for it.

## Develop

```bash
cargo test --workspace
```

Set `CREWROOM_HOME` to a temporary folder to try the app without touching your real `~/.crewroom`.
`CREWROOM_DEBUG_VIEW=<file>` makes the app write its latest view as JSON, for debugging.

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems
privately as described in [SECURITY.md](SECURITY.md).

## License

MIT. See [LICENSE](LICENSE).
