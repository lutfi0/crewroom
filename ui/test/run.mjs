// Runs the desk scenarios (desk.harness.ts) in a headless browser and prints what each one found.
//   node test/run.mjs            every scenario
//   node test/run.mjs quick -v   one scenario, with its timeline
// The browser's clock is run fast, so the waits inside the desk (up to 90 seconds) take a moment.
import { build } from "esbuild";
import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { cp, mkdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const out = resolve("test/out");
await rm(out, { recursive: true, force: true });
await mkdir(out, { recursive: true });
await build({ entryPoints: ["test/desk.harness.ts"], outfile: join(out, "harness.js"), bundle: true, logLevel: "warning", target: "es2022", platform: "browser", format: "iife" });
await cp("public/style.css", join(out, "style.css"));
await cp("node_modules/@xterm/xterm/css/xterm.css", join(out, "xterm.css"));
await writeFile(
  join(out, "index.html"),
  `<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="xterm.css"><link rel="stylesheet" href="style.css"></head>
<body class="desk"><main><section id="desk"></section></main><pre id="result"></pre><script src="harness.js"></script></body></html>`,
);

const browser = [
  process.env.CREWROOM_TEST_BROWSER,
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
].find((p) => p && existsSync(p));
if (!browser) {
  console.error("No Chrome or Edge found. Set CREWROOM_TEST_BROWSER to a Chromium browser.");
  process.exit(2);
}

const page = pathToFileURL(join(out, "index.html")).href;
function load(name) {
  const profile = join(tmpdir(), `crewroom-desk-test-${process.pid}-${name || "list"}`);
  const args = ["--headless=new", "--disable-gpu", "--no-first-run", `--user-data-dir=${profile}`, "--window-size=1400,900", "--virtual-time-budget=130000", "--dump-dom", `${page}?s=${name}`];
  return new Promise((done) => {
    execFile(browser, args, { maxBuffer: 64e6, timeout: 120_000 }, (err, stdout) => {
      void rm(profile, { recursive: true, force: true }).catch(() => undefined);
      const m = /<pre id="result"([^>]*)>([\s\S]*?)<\/pre>/.exec(stdout ?? "");
      const unescape = (s) => s.replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&");
      const thrown = /data-error="([^"]*)"/.exec(m?.[1] ?? "")?.[1];
      let r;
      try {
        r = JSON.parse(unescape(m?.[2] ?? ""));
      } catch {
        r = { name, ok: false, problems: [`no result from the page${err ? `: ${err.message.split("\n")[0]}` : ""}`], log: [] };
      }
      if (thrown && r.problems) {
        r.ok = false;
        r.problems.push(`the page threw: ${unescape(thrown).trim()}`);
      }
      done(r);
    });
  });
}

const args = process.argv.slice(2);
const verbose = args.includes("-v");
const asked = args.filter((a) => !a.startsWith("-"));
const names = asked.length ? asked : (await load("")).names ?? [];
if (!names.length) {
  console.error("The harness page did not list its scenarios.");
  process.exit(2);
}
const results = await Promise.all(names.map(load));
let bad = 0;
for (const r of results) {
  console.log(`${r.ok ? "ok  " : "FAIL"} ${r.name.padEnd(16)} ${r.what ?? ""}`);
  for (const p of r.problems ?? []) console.log(`       - ${p}`);
  if (verbose || !r.ok) for (const l of r.log ?? []) console.log(`       ${l}`);
  if (!r.ok) bad++;
}
console.log(`\n${results.length - bad} of ${results.length} scenarios are fine.`);
process.exit(bad ? 1 : 0);
