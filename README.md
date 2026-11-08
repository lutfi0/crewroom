# Crewroom

See every AI coding tool on your machine as one persistent crew in a pixel-art office.

You keep working where you already work: the terminal, VS Code, or a desktop app. Crewroom
reads what those tools already write to disk, groups your sessions into crew members with a
role and a memory, and shows who is working, who is waiting for you and who is off shift.
When one tool runs out of quota, a crew member can hand the job over to another tool.

> Status: early. Stage 1 (local history readers) works. There is no office UI yet.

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
- Nothing is sent anywhere. `--files` lists every file a scan opened.

## Try it

Requires Node.js 20 or later.

```bash
npm install
npm run scan
```

Options: `npm run scan -- --all` (include subagents and reviewers), `--files`, `--json`.

## Develop

```bash
npm test
npm run typecheck
```

## License

MIT. See [LICENSE](LICENSE).
