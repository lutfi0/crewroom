# Crewroom

See every AI coding tool on your machine as one persistent crew in a pixel-art office.

You keep working where you already work: the terminal, VS Code, or a desktop app. Crewroom
reads what those tools already write to disk, groups your sessions into crew members with a
role and a memory, and shows who is working, who is waiting for you and who is off shift.
When one tool runs out of quota, a crew member can hand the job over to another tool.

> Status: early. Local history readers and crew staffing work from the command line. There is no office UI yet.

## What it reads today

| Tool | Where | Notes |
|---|---|---|
| Claude Code (terminal, VS Code, desktop Code tab) | `~/.claude/projects`, `~/.claude/sessions` | Live status comes from per-process files that are not a documented interface |
| Codex (CLI, VS Code, ChatGPT desktop) | `~/.codex/sessions`, `~/.codex/archived_sessions` | Automatic approval reviewers are filtered out |

## Privacy

- Read-only. Crewroom never writes to these folders.
- It reads only the folders listed above. Tool config folders are outside them.
- Files that may hold credentials (`*credential*`, `auth.json`, `*.key`, `*.pem`, `.env*`,
  anything with `secret` or `cookie` in the name) are never opened, even inside those folders.
- Prompt excerpts are redacted (keys, tokens, email addresses, your home folder) before they
  leave the reader.
- `scan` sends nothing anywhere. `--files` lists every file a scan opened.
- `staff` sends a short digest of your sessions (titles, redacted prompt excerpts, folder names
  without paths, tool counts, dates) to your own Claude Code (`claude -p`), which runs on your own
  plan. Crewroom never reads or stores your sign-in. The model runs with no tools and no MCP
  servers. `staff --dry-run` prints exactly what would be sent.
- Crewroom writes only to its own folder, `~/.crewroom` (or `CREWROOM_HOME`).

## Try it

Requires Node.js 20 or later.

```bash
npm install
npm run scan            # what Crewroom can see
npm run staff           # turn your sessions into crew members (needs Claude Code)
npm run crew            # show the saved crew
```

Scan options: `--all` (include subagents and reviewers), `--files`, `--json`.
Staff options: `--dry-run`, `--no-save`, `--reset`, `--lang <language>`, `--model <alias>`.
Pass options after `--`, for example `npm run staff -- --dry-run`.

Running `staff` again later only sends sessions the crew has not seen yet. New work joins existing
members, and names or roles you edited in `crew.json` are kept.

## Develop

```bash
npm test
npm run typecheck
```

## License

MIT. See [LICENSE](LICENSE).
