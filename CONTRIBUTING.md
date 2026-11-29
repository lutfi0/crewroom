# Contributing to Crewroom

Thanks for wanting to help. Bug reports, ideas, new history readers and fixes are all welcome.

## Before you start

- For a bug, open an issue with what you did, what you expected and what happened. Say which
  operating system and which AI tools you use.
- For a larger change (a new feature, a new tool reader, a change to how agents are installed),
  open an issue first so we can agree on the shape before you spend time on it.
- Small fixes (typos, wording, an obvious bug) can go straight to a pull request.

## Set up

You need Rust stable and Node.js 20 or newer.

```bash
git clone https://github.com/lutfi0/crewroom.git
cd crewroom
npm --prefix ui install
npm --prefix ui run build
cargo test --workspace
npm --prefix ui test
```

Set `CREWROOM_HOME` to an empty temporary folder while you work, so the app does not touch your
real `~/.crewroom`. The README's "Technical details" part explains the layout of the repository.

## Ground rules

Crewroom reads people's private AI conversations, so a few rules are firm:

- **Read-only by default.** Readers only read a tool's files. Writing into a tool's folder is
  allowed only where the README says so (agents a person hired into that tool, the MCP
  registration), and only for files Crewroom marked as its own. Never overwrite a file Crewroom
  did not write.
- **Never touch credentials.** Do not open, read or copy a tool's auth, token or key files, not
  even to check that someone is signed in.
- **Nothing leaves the machine.** No telemetry, no network calls besides the update check and the
  AI tools the person already uses.
- **No real data in the repository.** Tests and screenshots use made-up names, folders and
  conversations (`C:/Users/me`, `D:/Projects/Notebook`, the demo crew). Never commit a real
  transcript, path or name.
- **English and Turkish.** Every text a person sees goes through `ui/src/i18n.ts` and needs both
  languages. If you do not speak Turkish, add the English text and say so in the pull request;
  someone will fill it in.

## Pull requests

- Keep a pull request to one change, with tests for it (`cargo test --workspace` and, for the
  interface, `npm --prefix ui test`).
- Write commit messages as a short sentence in the imperative ("Read Amp threads from the new
  folder").
- Describe what a person will notice, not only what the code does.

By contributing you agree that your work is released under the [MIT License](LICENSE).
