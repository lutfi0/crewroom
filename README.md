# Crewroom

See every AI coding tool on your machine as one persistent crew in a pixel-art office.

You keep working where you already work: the terminal, VS Code, or a desktop app. Crewroom
reads what those tools already write to disk, groups your sessions into crew members with a
role and a memory, and shows who is working, who is waiting for you and who is off shift.

Every crew member starts as a **freelancer**: one job, gathered from all your tools. You can turn
one into an **agent**. An agent is a real agent of one AI of your choice (Claude Code, Codex,
Antigravity or Kimi Code), with rules you approved and an optional character, and it stays in that
AI. When a freelancer's tool runs out of quota, the job can be handed over to another tool.

> Status: MVP. Windows desktop app with a live pixel office, crew staffing, agents, resume and shift handoff.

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
- `staff` sends a short digest of your sessions (titles, redacted prompt excerpts, folder names
  without paths, tool counts, dates) to your own AI tool (Claude Code, Codex, Antigravity or Kimi Code), which runs
  on your own plan. Crewroom never reads or stores your sign-in. The model runs with no tools and no MCP
  servers. `staff --dry-run` prints exactly what would be sent.
- Crewroom writes only to its own folder, `~/.crewroom` (or `CREWROOM_HOME`), its agents' files in
  their own AI's agents folder, and, only for the
  project folders you tick for an agent, its own marked section of `CLAUDE.md` or `AGENTS.md` (in a
  git repository those files are added to `.gitignore`).
- "Connect conversations" also changes your AI tools' own settings, and "Disconnect" undoes every
  one of these. It registers the read-only `crewroom` MCP server, adds the rule `mcp__crewroom`
  to Claude Code's `permissions.allow` (and approves the four tools in Codex's `config.toml`) so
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

## The app

The interface speaks plain Turkish or English (it follows the computer's language; change it in
Settings) and avoids developer words.

- **Welcome steps:** shows which AI tools and how many conversations were found (nothing is sent),
  sorts them into jobs with your own AI tool or by project folder, then lets you check the crew:
  rename, merge two people, or remove one.
- **The office:** agents work in the closed office at the top, freelancers share the open space below it, and members with nothing running rest in the break room.
- **The desk:** every conversation in one list, grouped by person. Read one as a chat or carry it on
  in its real terminal; move it to another person from its title, and sort the ones that belong to
  nobody with one button. Someone's card opens over the list, without leaving it.
- **Today:** who is waiting for you (with a Windows notification), who is working, who ran out of
  quota, new conversations that belong to nobody yet, and recently sorted ones you can move with one
  click.
- **Continue:** brings an open conversation's window (or Windows Terminal tab) to the front, or
  resumes it in a terminal when it is closed.
- **New conversation:** opens a tool in the member's project folder; terminal tools start in a clean
  terminal at the desk. Conversations started this way belong to that member for sure.
- **Usage limits:** when Claude Code or Codex hits its limit, the member shows it. A freelancer can
  continue in another tool with a handover note; an agent waits for its own AI.
- **Agents:** Crewroom reads a member's past conversations and drafts the rules you kept asking
  for. You check them, pick the AI and optionally a character (up to two traits). The member then
  becomes a real agent of that AI (see "Agents" above).

Crewroom is written in Rust. The desktop app is built with [Tauri 2](https://tauri.app) (a small
native shell around the system WebView; the installer is a few MB). The pixel office itself is
drawn by web code in `ui/`.

```bash
# Needs Rust stable; Node.js 20+ is used only to bundle the interface
npm --prefix ui install
npm --prefix ui run build
cargo build --release -p crewroom-app -p crewroom-mcp   # target/release/Crewroom.exe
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
| `crates/mcp` | `crewroom-mcp`: the read-only MCP server (stdio) that lets a chat read the same member's other chats |
| `crates/cli` | `crewroom-cli`: the command line |
| `src-tauri` | `crewroom-app`: the desktop app (commands, scan loop, notifications) |
| `ui` | The pixel-office interface (TypeScript, bundled with esbuild into `ui/dist`) |

## Develop

```bash
cargo test --workspace
```

Set `CREWROOM_HOME` to a temporary folder to try the app without touching your real `~/.crewroom`.
`CREWROOM_DEBUG_VIEW=<file>` makes the app write its latest view as JSON, for debugging.

## License

MIT. See [LICENSE](LICENSE).
